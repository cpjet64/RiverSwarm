. (Join-Path $PSScriptRoot 'Layout.ps1')
. (Join-Path $PSScriptRoot '../../ci/windows-tools.ps1')

function Invoke-PackageTool([string]$Tool, [string[]]$ToolArguments, [string]$ErrorMessage) {
    Invoke-RiverPython -Arguments (@((Join-Path $PSScriptRoot $Tool)) + $ToolArguments)
    if ($LASTEXITCODE -eq 28) { throw [IO.IOException]::new('Package storage exhausted.', -2147024784) }
    if ($LASTEXITCODE -ne 0) { throw $ErrorMessage }
}

function Assert-PairPayload([string]$Installed, [string]$Portable, [string]$Version, [string]$Commit, [switch]$Fixture) {
    $policy = Join-Path $PSScriptRoot '../../ci/signing'
    if ($Fixture) { . (Join-Path $policy 'common.ps1') }
    foreach ($kind in 'installed','portable') {
        $dir = if ($kind -eq 'installed') { $Installed } else { $Portable }
        $manifest = Join-Path $dir $manifestName
        $cat = Join-Path $dir $catalogName
        if ($Fixture) { Invoke-RiverCatalog $manifest $cat }
        else { Invoke-ReleaseScript (Join-Path $policy 'verify-file.ps1') @{Path=$cat; Member=$manifest} }
        $data = Assert-PayloadManifest $dir $Version $kind $Commit
        if (!$Commit) { $Commit = $data.source_commit }
        foreach ($entry in $payloadPaths) {
            $path = Join-Path $dir $entry
            Assert-X64Executable $path
            if (!$Fixture) { Invoke-ReleaseScript (Join-Path $policy 'verify-file.ps1') @{Path=$path} }
        }
    }
    foreach ($entry in $payloadPaths) {
        if ((Get-FileHash -LiteralPath (Join-Path $Installed $entry)).Hash -ne
            (Get-FileHash -LiteralPath (Join-Path $Portable $entry)).Hash) {
            throw "Installed and portable payloads differ at $entry."
        }
    }
}

function Write-PayloadZip([string]$Path, [string]$Directory) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::Open($Path, 'Create')
    try {
        foreach ($relative in ($payloadPaths + $manifestName + $catalogName)) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $Directory $relative), $relative)
        }
    } finally { $archive.Dispose() }
}

function New-ReleasePair([string]$Version, [string]$Stage, [string]$OutputDirectory, [switch]$Fixture) {
    Assert-ReleaseVersion $Version
    $stageRoot = (Assert-PlainPath $Stage).FullName
    $installed = Join-Path $stageRoot 'installed'
    $portable = Join-Path $stageRoot 'portable'
    $tool = (Assert-PlainPath (Join-Path $stageRoot 'tools/riverswarm-setup.exe')).FullName
    Assert-X64Executable $tool
    Assert-PairPayload $installed $portable $Version '' -Fixture:$Fixture
    $output = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($OutputDirectory)).FullName
    $base = "RiverSwarm-$Version-windows-x64"
    if ($Fixture) { $base = 'Fixture-' + $base }
    foreach ($name in "$base-setup.exe","$base.zip") {
        if (Test-Path -LiteralPath (Join-Path $output $name)) { throw "Output already exists: $name" }
    }
    $scratch = [IO.Directory]::CreateDirectory((Join-Path $output ('.build-'+[guid]::NewGuid().ToString('N')))).FullName
    $retain = $false
    try {
        $exe = Join-Path $scratch "$base-setup.exe"
        [IO.File]::Copy($tool, $exe)
        $inner = Join-Path $scratch 'installed.zip'
        Write-PayloadZip $inner $installed
        Invoke-PackageTool 'setup_resources.py' @('embed',$exe,$inner) 'Could not embed the installed payload in setup.'
        $zip = Join-Path $scratch "$base.zip"
        Write-PayloadZip $zip $portable
        [IO.File]::Move($exe, (Join-Path $output "$base-setup.exe"))
        try { [IO.File]::Move($zip, (Join-Path $output "$base.zip")) }
        catch {
            if (!(Test-ReleaseStorageFailure $_.Exception)) { [IO.File]::Move((Join-Path $output "$base-setup.exe"), $exe) }
            throw
        }
    } catch {
        $retain = Test-ReleaseStorageFailure $_.Exception
        throw
    } finally {
        if (!$retain -and [IO.Path]::GetDirectoryName($scratch) -eq $output -and [IO.Path]::GetFileName($scratch) -match '^\.build-[0-9a-f]{32}$') {
            [IO.Directory]::Delete($scratch, $true)
        }
    }
}
