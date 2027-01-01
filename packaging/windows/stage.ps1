[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$BinaryDirectory,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne 'Win32NT') { throw 'Windows packaging requires native Windows.' }
. (Join-Path $PSScriptRoot 'Layout.ps1')
[void](Get-MsiVersion $Version)
$target = [IO.Path]::GetFullPath($Destination)
if (Test-Path -LiteralPath $target) {
    if (!(Assert-PlainPath $target).PSIsContainer -or @(Get-ChildItem -Force -LiteralPath $target).Count) {
        throw 'Use an empty or unused staging directory.'
    }
}
foreach ($name in 'riverswarm.exe','riverswarm-desktop.exe','riverswarm-update.exe') {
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
$csc = Join-Path ([Environment]::SystemDirectory) '..\Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $csc /nologo /target:winexe /platform:x64 /optimize+ ("/out:" + (Join-Path $privateTools 'ReleaseGuard.exe')) (Join-Path $PSScriptRoot 'ReleaseGuard.cs')
if ($LASTEXITCODE -ne 0) { throw 'Failed to compile the MSI maintenance guard.' }
