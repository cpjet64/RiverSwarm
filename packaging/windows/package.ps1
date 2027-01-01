[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$WixPath,
    [string]$SigningVerifier = (Join-Path $PSScriptRoot '../../ci/signing/verify-file.ps1'),
    [switch]$UnsignedFixture
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'Layout.ps1')
. (Join-Path $PSScriptRoot 'Msi.ps1')
[void](Get-MsiVersion $Version)
$stageRoot = (Assert-PlainPath $Stage).FullName
$installed = Join-Path $stageRoot 'installed'
$portable = Join-Path $stageRoot 'portable'
$guardFile = (Assert-PlainPath (Join-Path $stageRoot 'tools/ReleaseGuard.exe')).FullName
Assert-X64Executable $guardFile
$first = Assert-PayloadManifest $installed $Version 'installed' ''
$second = Assert-PayloadManifest $portable $Version 'portable' $first.source_commit
foreach ($entry in $first.files) {
    $other = $second.files | Where-Object { $_.path -ceq $entry.path }
    if ($entry.sha256 -cne $other.sha256) { throw "Flavors disagree on $($entry.path)." }
}
if (!$UnsignedFixture) {
    if (!(Test-Path -LiteralPath $SigningVerifier -PathType Leaf)) { throw 'The release signing verifier is required.' }
    & $SigningVerifier -Path $guardFile
    if (!$?) { throw 'Release guard signature verification failed.' }
    foreach ($directory in $installed,$portable) {
        foreach ($name in $payloadPaths) {
            & $SigningVerifier -Path (Join-Path $directory $name)
            if (!$?) { throw "Invalid staged PE signature: $name" }
        }
        & $SigningVerifier -Path (Join-Path $directory $catalogName) -Member (Join-Path $directory $manifestName)
        if (!$?) { throw 'Invalid staged inventory catalog.' }
    }
}
$output = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($OutputDirectory)).FullName
$base = "RiverSwarm-$Version-windows-x64"
foreach ($ext in 'msi','zip') {
    if (Test-Path -LiteralPath (Join-Path $output "$base.$ext")) { throw "Output already exists: $base.$ext" }
}
$scratch = [IO.Directory]::CreateDirectory((Join-Path $output ('.build-'+[guid]::NewGuid().ToString('N')))).FullName
try {
    $msi = Join-Path $scratch "$base.msi"
    New-WindowsMsi -Version $Version -Payload $installed -Guard $guardFile -OutputFile $msi -Scratch (Join-Path $scratch 'obj') -WixPath $WixPath
    $zip = Join-Path $scratch "$base.zip"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    try {
        foreach ($relative in ($payloadPaths + $manifestName + $catalogName)) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $portable $relative), $relative)
        }
    } finally { $archive.Dispose() }
    [IO.File]::Move($msi, (Join-Path $output "$base.msi"))
    try { [IO.File]::Move($zip, (Join-Path $output "$base.zip")) }
    catch { [IO.File]::Move((Join-Path $output "$base.msi"), $msi); throw }
} finally {
    if ([IO.Path]::GetDirectoryName($scratch) -eq $output -and [IO.Path]::GetFileName($scratch) -match '^\.build-[0-9a-f]{32}$') {
        [IO.Directory]::Delete($scratch, $true)
    }
}
