[CmdletBinding()]
param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)]$Signature)

. (Join-Path $PSScriptRoot '../windows-tools.ps1')
$item = Get-RiverFile $Path
$fileHash = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash
$leaf = if ($Signature.SignerCertificate) { Get-CertificateDigest $Signature.SignerCertificate } else { 'absent' }
$tsa = if ($Signature.TimeStamperCertificate) { Get-CertificateDigest $Signature.TimeStamperCertificate } else { 'absent' }
Write-Host "Rejected CAT SHA256=$fileHash size=$($item.Length) Windows=$($Signature.Status) type=$($Signature.SignatureType) signerSHA256=$leaf timestampSHA256=$tsa"

$tool = Get-RiverSignTool
$ErrorActionPreference = 'Continue'
$PSNativeCommandUseErrorActionPreference = $false
$sdk = & $tool verify /pa /all /tw /v $item.FullName 2>&1
$sdkExit = $LASTEXITCODE
$codes = @([regex]::Matches(($sdk -join ' '), '\b0x[0-9a-fA-F]{8}\b') |
    ForEach-Object { $_.Value } | Sort-Object -Unique)
Write-Host "SignTool verify /pa /all /tw exit=$sdkExit HRESULT=[$($codes -join ',')]"
Invoke-RiverPython (Join-Path $PSScriptRoot 'catalog_evidence.py') $item.FullName

if ($item.Length -le 4MB) {
    try {
        Add-Type -AssemblyName System.Security -ErrorAction Stop
        $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
        $cms.Decode([IO.File]::ReadAllBytes($item.FullName))
        if ($cms.SignerInfos.Count -eq 1) {
            $signer = $cms.SignerInfos[0]
            $pin = if ($signer.Certificate) { Get-CertificateDigest $signer.Certificate } else { 'absent' }
            $timeAttributes = @($signer.UnsignedAttributes | Where-Object { $_.Oid.Value -eq '1.3.6.1.4.1.311.3.3.1' })
            Write-Host "CMS signerSHA256=$pin RFC3161-attributes=$($timeAttributes.Count) (metadata only)"
        } else { Write-Host "CMS signer count=$($cms.SignerInfos.Count)" }
    } catch { Write-Host 'CMS metadata unavailable.' }
}
