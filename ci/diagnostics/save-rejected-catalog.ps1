[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ReturnedPath,
    [Parameter(Mandatory)][ValidatePattern('^audit-[a-f0-9]{32}$')][string]$Receipt,
    [Parameter(Mandatory)][ValidatePattern('^[a-f0-9]{64}$')][string]$InputSha256
)
. (Join-Path $PSScriptRoot '../windows-tools.ps1')
Invoke-RiverPython -Arguments @(
    (Join-Path $PSScriptRoot 'capture_catalog.py'), $ReturnedPath, $Receipt, $InputSha256
)
if ($LASTEXITCODE -ne 0) { throw 'The rejected response did not qualify for private capture.' }
