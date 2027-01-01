$ErrorActionPreference = 'Stop'

function Get-RiverFile([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular artifact: $Path"
    }
    return $item
}

function New-SigningScratch {
    $base = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\.ci-cache\signing'))
    [void][IO.Directory]::CreateDirectory($base)
    return [IO.Directory]::CreateDirectory((Join-Path $base ([guid]::NewGuid().ToString('N')))).FullName
}

function Get-RiverSignTool {
    $kits = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Windows Kits\10\bin'
    $versions = Get-ChildItem -LiteralPath $kits -Directory |
        Where-Object Name -Match '^\d+\.\d+\.\d+\.\d+$' |
        Sort-Object { [version]$_.Name } -Descending
    foreach ($version in $versions) {
        $path = Join-Path $version.FullName 'x64\signtool.exe'
        if ([IO.File]::Exists($path)) { return $path }
    }
    throw 'Install the x64 Windows SDK Signing Tools on the protected Windows runner.'
}

function Get-CertificateDigest($Certificate) {
    $hasher = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($hasher.ComputeHash($Certificate.RawData)).Replace('-','') }
    finally { $hasher.Dispose() }
}

function Test-RevocationLocator($Certificate) {
    # A distribution point or authority-information-access extension may
    # advertise a CRL or OCSP responder. Preserve fail-closed lookup for both.
    foreach ($extension in $Certificate.Extensions) {
        if ($extension.Oid.Value -in '2.5.29.31','1.3.6.1.5.5.7.1.1') { return $true }
    }
    return $false
}

function Assert-PinnedPublisherChain($Publisher, $Policy) {
    $chain = [Security.Cryptography.X509Certificates.X509Chain]::new()
    $root = $null
    $issuer = $null
    try {
        $root = [Security.Cryptography.X509Certificates.X509Certificate2]::new(
            (Join-Path $PSScriptRoot 'certs\root.der'))
        $issuer = [Security.Cryptography.X509Certificates.X509Certificate2]::new(
            (Join-Path $PSScriptRoot 'certs\intermediate.der'))
        $settings = $chain.ChainPolicy
        [void]$settings.ExtraStore.Add($issuer)
        if ($settings.PSObject.Properties['CustomTrustStore']) {
            $settings.TrustMode = 'CustomRootTrust'
            [void]$settings.CustomTrustStore.Add($root)
        } else {
            # .NET Framework still requires the root to be trusted by Windows.
            [void]$settings.ExtraStore.Add($root)
        }
        [void]$settings.ApplicationPolicy.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3'))
        $settings.RevocationMode = 'Online'
        $settings.RevocationFlag = 'ExcludeRoot'
        # Authenticode and SignTool evaluate validity at the verified timestamp.
        $flags = [Security.Cryptography.X509Certificates.X509VerificationFlags]::IgnoreNotTimeValid
        if (!(Test-RevocationLocator $Publisher)) {
            $flags = $flags -bor [Security.Cryptography.X509Certificates.X509VerificationFlags]::IgnoreEndRevocationUnknown
        }
        if (!(Test-RevocationLocator $issuer)) {
            $flags = $flags -bor [Security.Cryptography.X509Certificates.X509VerificationFlags]::IgnoreCertificateAuthorityRevocationUnknown
        }
        $settings.VerificationFlags = $flags
        $valid = $chain.Build($Publisher)
        $actual = @($chain.ChainElements | ForEach-Object { Get-CertificateDigest $_.Certificate })
        $expected = @($Policy.publisherSha256, $Policy.intermediateSha256, $Policy.rootSha256)
        if (!$valid -or $actual.Count -ne 3 -or ($actual -join '/') -ne ($expected -join '/')) {
            $status = @($chain.ChainStatus | ForEach-Object { $_.Status.ToString() }) -join ','
            throw "Publisher hierarchy verification failed (built=$valid, status=[$status], observed SHA-256=[$($actual -join ',')])."
        }
    } finally {
        $chain.Dispose()
        if ($issuer) { $issuer.Dispose() }
        if ($root) { $root.Dispose() }
    }
}

function Assert-RiverPublisher([string]$Path) {
    $policy = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'trust.json') | ConvertFrom-Json
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
        !$signature.TimeStamperCertificate -or !$signature.SignerCertificate -or
        (Get-CertificateDigest $signature.SignerCertificate) -ne $policy.publisherSha256) {
        if ([IO.Path]::GetExtension($Path) -ieq '.cat') {
            try { & (Join-Path $PSScriptRoot 'catalog-evidence.ps1') -Path $Path -Signature $signature }
            catch { Write-Host 'Additional rejected catalog diagnostics unavailable.' }
        }
        throw "A valid embedded, timestamped Curt P. Software signature is required: $Path"
    }

    $tool = Get-RiverSignTool
    & $tool verify /pa /all /tw /v $Path | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Windows SDK signature/timestamp verification failed ($LASTEXITCODE): $Path" }
    Assert-PinnedPublisherChain $signature.SignerCertificate $policy
}

function Assert-CatalogContents([string]$Catalog, [string]$MemberDirectory, [string]$MemberName, [string]$Digest) {
    $result = Test-FileCatalog -CatalogFilePath $Catalog -Path $MemberDirectory -Detailed -ErrorAction Stop
    $names = @($result.CatalogItems.Keys)
    if ($result.Status -ne 'Valid' -or $result.HashAlgorithm -ne 'SHA256' -or
        $names.Count -ne 1 -or $names[0] -cne $MemberName -or $result.CatalogItems[$MemberName] -ne $Digest) {
        throw "The SHA-256 catalog must contain exactly the expected file and digest: $MemberName"
    }
}

function Invoke-RiverCatalog([string]$MemberPath, [string]$CatalogPath, [switch]$Create) {
    $member = Get-RiverFile $MemberPath
    if ($member.Name -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._+-]{0,179}$' -or
        $member.Extension -notin '.exe', '.msi', '.zip', '.json') { throw 'Unsupported catalog member name.' }
    $setup = $member.Extension -ieq '.exe'
    if ($setup -and $member.Name -cnotmatch '^RiverSwarm-[0-9][0-9A-Za-z.+-]*-windows-x64-setup\.exe$') {
        throw 'Only the canonical release setup EXE can use a setup digest record.'
    }
    $scratch = New-SigningScratch
    $memberDirectory = [IO.Directory]::CreateDirectory((Join-Path $scratch 'member')).FullName
    $name = if ($setup) { $member.Name + '.sha256.bin' } else { $member.Name + '.bin' }
    $copy = Join-Path $memberDirectory $name
    $unsigned = Join-Path $scratch 'release.cat'
    $temporary = $null
    $lock = $null
    try {
        $lock = $member.Open([IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        if ($setup) {
            # Windows hashes recognizable PE images using Authenticode conventions.
            # This plain-text member binds every byte, including the certificate table.
            $rawHash = (Get-FileHash -LiteralPath $member.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            [IO.File]::WriteAllText($copy, $rawHash, [Text.Encoding]::ASCII)
        } else { [IO.File]::Copy($member.FullName, $copy) }
        $digest = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash
        if ($Create) {
            [void](New-FileCatalog -CatalogVersion 2.0 -CatalogFilePath $unsigned -Path $memberDirectory)
            Assert-CatalogContents $unsigned $memberDirectory $name $digest
            & (Join-Path $PSScriptRoot 'sign-file.ps1') -Path $unsigned
            Assert-CatalogContents $unsigned $memberDirectory $name $digest
            $temporary = Join-Path ([IO.Path]::GetDirectoryName($CatalogPath)) ('.sign-' + [guid]::NewGuid().ToString('N') + '.cat')
            [IO.File]::Copy($unsigned, $temporary, $false)
            [IO.File]::Move($temporary, $CatalogPath)
        } else {
            Assert-CatalogContents $CatalogPath $memberDirectory $name $digest
        }
    } finally {
        if ($lock) { $lock.Dispose() }
        if ($temporary) { [IO.File]::Delete($temporary) }
        [IO.File]::Delete($unsigned)
        [IO.File]::Delete($copy)
        [IO.Directory]::Delete($memberDirectory)
        [IO.Directory]::Delete($scratch)
    }
}
