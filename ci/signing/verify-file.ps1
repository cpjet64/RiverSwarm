[CmdletBinding()]
param([Parameter(Mandatory)][string]$Path, [string]$Member)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$file = Get-RiverFile $Path
if ($file.Extension -notin '.exe','.dll','.msi','.cat') { throw 'Unsupported signed artifact type.' }
if ($Member -and $file.Extension -ne '.cat') { throw 'A separate member is valid only for a catalog.' }
$lock = $file.Open([IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
try {
    Assert-RiverPublisher $file.FullName
    if ($Member) { Invoke-RiverCatalog $Member $file.FullName }
} finally { $lock.Dispose() }
Write-Host "Verified the pinned publisher and timestamp for $($file.Name)."
