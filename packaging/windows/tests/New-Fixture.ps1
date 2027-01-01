[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][string]$WixPath,
    [string]$Version = '0.0.9',
    [string]$SourceCommit = '0000000000000000000000000000000000000001'
)
$ErrorActionPreference = 'Stop'
$packaging = Split-Path $PSScriptRoot -Parent
. (Join-Path $packaging 'Layout.ps1')
[void](Get-MsiVersion $Version)
# Fixtures contain Windows system executables and synthetic updater files. Never release them.
$root = [IO.Path]::GetFullPath($Directory)
if (Test-Path -LiteralPath $root) { throw 'Use a new fixture directory.' }
$bin = [IO.Directory]::CreateDirectory((Join-Path $root 'inputs')).FullName
foreach ($name in 'riverswarm.exe','riverswarm-desktop.exe','riverswarm-update.exe') {
    [IO.File]::Copy((Join-Path ([Environment]::SystemDirectory) 'whoami.exe'), (Join-Path $bin $name))
}
$stage = Join-Path $root 'stage'
& (Join-Path $packaging 'stage.ps1') -Version $Version -Destination $stage -BinaryDirectory $bin
foreach ($kind in 'installed','portable') {
    $flavor = Join-Path $stage $kind
    & (Join-Path $packaging 'manifest.ps1') -Version $Version -Kind $kind -PayloadDirectory $flavor -SourceCommit $SourceCommit
    $manifest = Join-Path $flavor $manifestName
    $catalog = Join-Path $flavor $catalogName
    [void](New-FileCatalog -Path $manifest -CatalogFilePath $catalog -CatalogVersion 2.0)
}
& (Join-Path $packaging 'package.ps1') -Version $Version -Stage $stage -OutputDirectory (Join-Path $root 'out') -WixPath $WixPath -UnsignedFixture
