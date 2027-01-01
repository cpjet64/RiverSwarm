param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?$')][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$SourceCommit
)
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
trap {
    if (Test-ReleaseStorageFailure $_.Exception) { exit 28 }
    break
}
$root = Split-Path -Parent $PSScriptRoot
$dir = (Get-Item -LiteralPath $Directory).FullName
$verifier = Join-Path $PSScriptRoot 'signing/verify-file.ps1'
$base = Join-Path $dir "RiverSwarm-$Version-windows-x64"
$record = Join-Path $dir 'candidate-record.json'
Invoke-ReleaseScript $verifier @{Path="$record.cat"; Member=$record}
Invoke-ReleaseScript $verifier @{Path="$base.msi"}
Invoke-ReleaseScript $verifier @{Path="$base.msi.cat"; Member="$base.msi"}
Invoke-ReleaseScript $verifier @{Path="$base.zip.cat"; Member="$base.zip"}
Use-PinnedWix $dir {
    param($wix)
    Invoke-ReleaseScript (Join-Path $root 'packaging/windows/tests/verify-pair.ps1') @{
        Version=$Version; SourceCommit=$SourceCommit; Msi="$base.msi"; Zip="$base.zip"; WixPath=$wix
        MsiCatalog="$base.msi.cat"; ZipCatalog="$base.zip.cat"; SigningVerifier=$verifier
    }
}
