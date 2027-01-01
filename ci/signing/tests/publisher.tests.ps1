[CmdletBinding()]
param([Parameter(Mandatory)][string]$SignedFixture)

$ErrorActionPreference = 'Stop'
$directory = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $directory 'common.ps1')

$file = Get-RiverFile $SignedFixture
Assert-RiverPublisher $file.FullName
$certificate = (Get-AuthenticodeSignature -LiteralPath $file.FullName).SignerCertificate
$policyPath = Join-Path $directory 'trust.json'
foreach ($pin in 'publisherSha256','intermediateSha256','rootSha256') {
    $policy = Get-Content -LiteralPath $policyPath -Raw | ConvertFrom-Json
    $policy.$pin = '0' * 64
    try { Assert-PinnedPublisherChain $certificate $policy } catch {
        if ($_.Exception.Message -notmatch 'Publisher hierarchy verification failed.*observed SHA-256=\[') { throw }
        continue
    }
    throw "An incorrect $pin passed publisher verification."
}
Write-Host "Verified the timestamped signature and rejected three incorrect pins for $($file.Name)."
