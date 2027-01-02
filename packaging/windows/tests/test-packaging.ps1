[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$packaging = Split-Path $PSScriptRoot -Parent
. (Join-Path $packaging 'Pair.ps1')
$version = '0.1.0-rc.1+offline'
$sha = 'a' * 40
$cache = [IO.Path]::GetFullPath((Join-Path $packaging '../../.ci-cache'))
$work = [IO.Directory]::CreateDirectory((Join-Path $cache ('fixture-'+[guid]::NewGuid().ToString('N')))).FullName

function Assert-Rejected([scriptblock]$Check, [string]$Message) {
    try { & $Check } catch {
        if ($_.Exception.Message -notmatch $Message) { throw }
        return
    }
    throw "Expected rejection matching $Message"
}

function Test-ReadOnlyDownload {
    . (Join-Path $PSScriptRoot 'LifecycleState.ps1')
    $source = Join-Path $work 'immutable.bin'
    $download = Join-Path $work 'download.bin'
    [IO.File]::WriteAllBytes($source, [byte[]](1,2,3))
    $digest = (Get-FileHash -LiteralPath $source).Hash
    try {
        (Get-Item -LiteralPath $source).IsReadOnly = $true
        Copy-LifecycleDownload $source $download $digest
        if ((Get-FileHash -LiteralPath $download).Hash -ne $digest) { throw 'Download bytes changed.' }
        [IO.File]::Delete($download)
        if (Test-Path -LiteralPath $download) { throw 'The offline repair test cannot remove its copy.' }
        Assert-Rejected { Copy-LifecycleDownload $source $download ('0' * 64) } 'copy mismatch'
        if (!(Get-Item -LiteralPath $source).IsReadOnly -or (Get-FileHash -LiteralPath $source).Hash -ne $digest) {
            throw 'Fixture preparation modified the original input.'
        }
    } finally {
        foreach ($path in $source,$download) {
            if (Test-Path -LiteralPath $path) { (Get-Item -LiteralPath $path).IsReadOnly = $false }
        }
    }
}

function Write-FixtureCatalog([string]$Directory, [string]$Kind) {
    $member = [IO.Directory]::CreateDirectory((Join-Path $work "$Kind-member")).FullName
    [IO.File]::Copy((Join-Path $Directory $manifestName), (Join-Path $member "$manifestName.bin"))
    $null = New-FileCatalog -CatalogVersion 2.0 -CatalogFilePath (Join-Path $Directory $catalogName) -Path $member
}

function Test-ZipTampering($Verify, [string]$PackagingTest) {
    $backup = Join-Path $work 'original.zip'
    [IO.File]::Copy($Verify.Zip, $backup)
    try {
        $archive = [IO.Compression.ZipFile]::Open($Verify.Zip, 'Update')
        try {
            $entry = $archive.GetEntry('riverswarm.exe')
            $entry.Delete()
            $stream = $archive.CreateEntry('riverswarm.exe').Open()
            try { $stream.WriteByte(0) } finally { $stream.Dispose() }
        } finally { $archive.Dispose() }
        Assert-Rejected { & $PackagingTest @Verify } 'Digest mismatch'
    } finally {
        [IO.File]::Copy($backup, $Verify.Zip, $true)
    }
}

$retain = $false
try {
    Test-ReadOnlyDownload
    Assert-ReleaseVersion '18446744073709551615.256.65536-rc.1'
    Assert-Rejected { Assert-ReleaseVersion '18446744073709551616.0.0' } 'uint64'
    Assert-Rejected { Assert-ReleaseVersion '1.0.0-01' } 'Noncanonical'
    $bin = [IO.Directory]::CreateDirectory((Join-Path $work 'bin')).FullName
    $stub = Join-Path $bin 'riverswarm-setup.exe'
    $source = Join-Path $PSScriptRoot 'setup_fixture.rs'
    $dynamic = Join-Path $work 'requires-redist.exe'
    & rustc --target x86_64-pc-windows-msvc -C target-feature=-crt-static -C debuginfo=0 -o $dynamic $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not build the dynamic runtime fixture.' }
    Assert-Rejected { Assert-X64Executable $dynamic } 'Unexpected Visual C\+\+ redistributable dependency'
    & rustc --target x86_64-pc-windows-msvc -C target-feature=+crt-static -C debuginfo=0 -o $stub $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile packaging fixture.' }
    foreach ($name in $payloadPaths) { [IO.File]::Copy($stub,(Join-Path $bin ([IO.Path]::GetFileName($name)))) }
    $stage = Join-Path $work 'stage'
    Invoke-ReleaseScript (Join-Path $packaging 'stage.ps1') @{Version=$version; BinaryDirectory=$bin; Destination=$stage}
    foreach ($kind in 'installed','portable') {
        $tree = Join-Path $stage $kind
        Invoke-ReleaseScript (Join-Path $packaging 'manifest.ps1') @{Version=$version; PayloadDirectory=$tree; Kind=$kind; SourceCommit=$sha}
        Write-FixtureCatalog $tree $kind
    }
    $out = Join-Path $work 'out'
    $build = @{Version=$version; Stage=$stage; OutputDirectory=$out}
    Assert-Rejected { & (Join-Path $packaging 'package.ps1') @build } 'timestamped'
    & (Join-Path $PSScriptRoot 'package-fixture.ps1') @build
    $base = Join-Path $out "Fixture-RiverSwarm-$version-windows-x64"
    $verify = @{Version=$version; SourceCommit=$sha; Setup="$base-setup.exe"; Zip="$base.zip"; Fixture=$true}
    Invoke-ReleaseScript (Join-Path $PSScriptRoot 'verify-pair.ps1') $verify
    Test-ZipTampering $verify (Join-Path $PSScriptRoot 'verify-pair.ps1')
    $verify.SourceCommit = 'b' * 40
    Assert-Rejected { & (Join-Path $PSScriptRoot 'verify-pair.ps1') @verify } 'Incorrect release identity'
    $verify.SourceCommit = $sha
    $original = Join-Path $work 'original-setup.exe'
    [IO.File]::Move($verify.Setup, $original)
    try {
        [IO.File]::Copy($stub, $verify.Setup)
        Assert-Rejected { & (Join-Path $PSScriptRoot 'verify-pair.ps1') @verify } 'manifest verification failed'
    } finally {
        [IO.File]::Delete($verify.Setup)
        [IO.File]::Move($original, $verify.Setup)
    }
    Invoke-ReleaseScript (Join-Path $PSScriptRoot 'verify-pair.ps1') $verify
    Write-Output 'Offline setup and portable package tests passed.'
} catch {
    $retain = Test-ReleaseStorageFailure $_.Exception
    throw
} finally {
    if (!$retain -and [IO.Path]::GetDirectoryName($work) -eq $cache -and [IO.Path]::GetFileName($work) -match '^fixture-[0-9a-f]{32}$') {
        [IO.Directory]::Delete($work, $true)
    }
}
