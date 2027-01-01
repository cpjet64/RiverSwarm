[CmdletBinding()]
param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$Catalog)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Catalog)
if ([IO.Path]::GetExtension($target) -ne '.cat' -or [IO.File]::Exists($target)) {
    throw 'Choose an unused .cat output path.'
}
Invoke-RiverCatalog $Path $target -Create
Write-Host "Created and verified catalog $([IO.Path]::GetFileName($target))."
