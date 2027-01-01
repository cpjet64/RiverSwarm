[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$directory = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $directory 'common.ps1')

function Expect-Failure([scriptblock]$Operation, [string]$Expected) {
    $entryExitCode = Get-Variable -Name LASTEXITCODE -Scope Global -ValueOnly -ErrorAction SilentlyContinue
    try { & $Operation } catch {
        if ($_.Exception.Message -notmatch $Expected) { throw }
        # An expected SDK rejection of an unsigned fixture can leave a nonzero
        # native exit status in the parent CI shell. Restore it only on this match.
        $global:LASTEXITCODE = $entryExitCode
        return
    }
    throw "Expected rejection matching $Expected."
}

function Test-TrustBundle {
    $trust = Get-Content -LiteralPath (Join-Path $directory 'trust.json') -Raw | ConvertFrom-Json
    if ($trust.format -ne 1) { throw 'Unrecognized trust bundle.' }
    foreach ($role in 'root','intermediate','publisher') {
        $der = [IO.File]::ReadAllBytes((Join-Path $directory "certs\$role.der"))
        if ([Convert]::ToBase64String($der) -cne $trust."${role}Certificate") {
            throw "The native and script trust anchors disagree for $role."
        }
        $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new($der)
        try {
            if ((Get-CertificateDigest $cert) -ne $trust."${role}Sha256") { throw "Wrong $role pin." }
            if ($cert.HasPrivateKey) { throw 'Only public certificates are allowed.' }
            if ($role -eq 'publisher') {
                $eku = @($cert.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' })
                if ($eku.Count -ne 1 -or '1.3.6.1.5.5.7.3.3' -notin $eku[0].EnhancedKeyUsages.Value) {
                    throw 'Invalid publisher EKU.'
                }
            }
        } finally { $cert.Dispose() }
    }
}

function Test-PackageCatalog {
    $scratch = New-SigningScratch
    $inputs = [IO.Directory]::CreateDirectory((Join-Path $scratch 'inputs')).FullName
    $name = 'riverswarm-package.json.bin'
    $file = Join-Path $inputs $name
    $extra = Join-Path $inputs 'extra.bin'
    $cat = Join-Path $scratch 'riverswarm-package.cat'
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes('{"format":1}')
        [IO.File]::WriteAllBytes($file, $bytes)
        $digest = (Get-FileHash -LiteralPath $file).Hash
        [void](New-FileCatalog -CatalogVersion 2.0 -Path $inputs -CatalogFilePath $cat)
        Assert-CatalogContents $cat $inputs $name $digest
        $wasCI = $env:GITLAB_CI
        try {
            $env:GITLAB_CI = 'false'
            Expect-Failure { & (Join-Path $directory 'sign-file.ps1') -Path $cat } 'protected RiverSwarm ref'
        } finally { $env:GITLAB_CI = $wasCI }
        Expect-Failure { Assert-CatalogContents $cat $inputs $name ('0' * 64) } 'expected file'
        Expect-Failure { Assert-CatalogContents $cat $inputs 'riverswarm.json.bin' $digest } 'expected file'
        [IO.File]::AppendAllText($file, 'changed')
        Expect-Failure { Assert-CatalogContents $cat $inputs $name $digest } 'expected file'
        [IO.File]::WriteAllBytes($file,$bytes)
        [IO.File]::WriteAllText($extra, 'extra')
        [IO.File]::Delete($cat)
        [void](New-FileCatalog -CatalogVersion 2.0 -Path $inputs -CatalogFilePath $cat)
        Expect-Failure { Assert-CatalogContents $cat $inputs $name $digest } 'expected file'
        Expect-Failure { & (Join-Path $directory 'verify-file.ps1') -Path $cat } 'timestamped'
    } finally {
        [IO.File]::Delete($extra)
        [IO.File]::Delete($file)
        [IO.File]::Delete($cat)
        [IO.Directory]::Delete($inputs)
        [IO.Directory]::Delete($scratch)
    }
}

function Test-SetupDigestRecord {
    $scratch = New-SigningScratch
    $dir = [IO.Directory]::CreateDirectory((Join-Path $scratch 'member')).FullName
    $name = 'RiverSwarm-0.1.0-rc.1-windows-x64-setup.exe'
    $setup = Join-Path $scratch $name
    $record = Join-Path $dir ($name + '.sha256.bin')
    $cat = Join-Path $scratch ($name + '.cat')
    try {
        [IO.File]::Copy((Join-Path ([Environment]::SystemDirectory) 'whoami.exe'), $setup)
        $rawHash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
        $text = [Text.Encoding]::ASCII.GetBytes($rawHash)
        if ($text.Length -ne 64) { throw 'Incorrect setup digest encoding.' }
        [IO.File]::WriteAllBytes($record, $text)
        [void](New-FileCatalog -CatalogVersion 2.0 -CatalogFilePath $cat -Path $dir)
        Invoke-RiverCatalog $setup $cat
        $stream = [IO.File]::Open($setup, 'Append', 'Write')
        try { $stream.WriteByte(0) } finally { $stream.Dispose() }
        Expect-Failure { Invoke-RiverCatalog $setup $cat } 'expected file and digest'
    } finally {
        [IO.File]::Delete($cat)
        [IO.File]::Delete($record)
        [IO.Directory]::Delete($dir)
        [IO.File]::Delete($setup)
        [IO.Directory]::Delete($scratch)
    }
}

Test-TrustBundle
Test-SetupDigestRecord
Test-PackageCatalog
Write-Host 'Verified the public pins and SHA-256 catalog gates, including rejection of tampering, extra members and unsigned catalogs.'
