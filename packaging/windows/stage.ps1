[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$BinaryDirectory,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne 'Win32NT') { throw 'Windows packaging requires native Windows.' }
. (Join-Path $PSScriptRoot 'Layout.ps1')
Assert-ReleaseVersion $Version
$target = [IO.Path]::GetFullPath($Destination)
if (Test-Path -LiteralPath $target) {
    if (!(Assert-PlainPath $target).PSIsContainer -or @(Get-ChildItem -Force -LiteralPath $target).Count) {
        throw 'Use an empty or unused staging directory.'
    }
}
foreach ($name in 'riverswarm.exe','riverswarm-desktop.exe','riverswarm-update.exe','riverswarm-setup.exe') {
    $source = Assert-PlainPath (Join-Path $BinaryDirectory $name)
    Assert-X64Executable $source.FullName
}
foreach ($kind in 'installed','portable') {
    $dest = Join-Path $target $kind
    [void][IO.Directory]::CreateDirectory((Join-Path $dest 'updater'))
    foreach ($name in $payloadPaths) {
        $source = Join-Path $BinaryDirectory ([IO.Path]::GetFileName($name))
        $file = Assert-PlainPath $source
        [IO.File]::Copy($file.FullName, (Join-Path $dest $name))
    }
}
$privateTools = [IO.Directory]::CreateDirectory((Join-Path $target 'tools')).FullName
[IO.File]::Copy((Join-Path $BinaryDirectory 'riverswarm-setup.exe'), (Join-Path $privateTools 'riverswarm-setup.exe'))
