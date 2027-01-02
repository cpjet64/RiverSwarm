#Requires -Version 5.1
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Directory)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. "$PSScriptRoot\Fixture.ps1"
Assert-WindowsX64

$media = New-TestDirectory $Directory
foreach ($source in Get-FixtureSources) {
    $target = Join-Path $media $source.Name
    $part = "$target.partial"
    $url = "$($source.Base)/$($source.Name)"
    Invoke-WebRequest -Uri $url -UseBasicParsing -MaximumRedirection 0 -TimeoutSec 240 -OutFile $part
    Assert-FixtureFile $source $part
    [IO.File]::Move($part, $target)
    Write-Output "$($source.Hash)  $($source.Name)"
}
