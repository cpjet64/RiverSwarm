[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$SourceCommit,
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Zip,
    [string]$WixPath,
    [string]$SigningVerifier,
    [string]$MsiCatalog,
    [string]$ZipCatalog
)
$ErrorActionPreference = 'Stop'
$packaging = Split-Path $PSScriptRoot -Parent
. (Join-Path $packaging 'Layout.ps1')
. (Join-Path $packaging 'Msi.ps1')
$msiVersion = Get-MsiVersion $Version
if ($SourceCommit -cnotmatch '\A[0-9a-f]{40}\z') { throw 'Expected the exact source commit.' }
$msiPath = (Assert-PlainPath $Msi).FullName
$zipPath = (Assert-PlainPath $Zip).FullName
$base = "RiverSwarm-$Version-windows-x64"
if ([IO.Path]::GetFileName($msiPath) -cne "$base.msi" -or [IO.Path]::GetFileName($zipPath) -cne "$base.zip") {
    throw 'Unexpected release asset filenames.'
}
$expected = $payloadPaths + $manifestName + $catalogName

function Test-ReleaseSignature([string]$File, [string]$Member) {
    if (!$SigningVerifier) { return }
    if ($Member) { & $SigningVerifier -Path $File -Member $Member }
    else { & $SigningVerifier -Path $File }
    if (!$?) { throw "Signature verification failed: $File" }
}

function Expand-KnownZip([string]$Path, [string]$Destination) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        Assert-FileSet @($archive.Entries | ForEach-Object FullName) $expected
        foreach ($entry in $archive.Entries) {
            $file = Join-Path $Destination $entry.FullName
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($file))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $file, $false)
        }
    } finally { $archive.Dispose() }
}

function Expand-KnownMsi([string]$Path, [string]$Destination, [string]$Work) {
    $dump = Join-Path $Work 'tables.wxs'
    $streams = Join-Path $Work 'streams'
    Invoke-Wix $WixPath @('msi','decompile',$Path,'-x',$streams,'-o',$dump)
    $doc = [xml][IO.File]::ReadAllText($dump)
    $ns = [Xml.XmlNamespaceManager]::new($doc.NameTable)
    $ns.AddNamespace('w','http://wixtoolset.org/schemas/v4/wxs')
    $package = $doc.SelectSingleNode('/w:Wix/w:Package', $ns)
    $release = $package.SelectSingleNode('w:Property[@Id="RIVERSWARM_RELEASE_VERSION"]',$ns)
    if ($package.GetAttribute('Name') -cne 'RiverSwarm' -or $package.GetAttribute('Manufacturer') -cne 'RiverSwarm' -or
        [guid]$package.GetAttribute('UpgradeCode') -ne [guid]$upgradeId -or $package.GetAttribute('Scope') -cne 'perUser' -or
        $package.GetAttribute('Version') -cne $msiVersion -or $release.GetAttribute('Value') -cne $Version) {
        throw 'MSI product metadata disagrees with the requested release.'
    }
    $files = @($doc.SelectNodes('//w:File', $ns))
    Assert-FileSet @($files | ForEach-Object { $_.GetAttribute('Id') }) @($expected | ForEach-Object { Get-FileId $_ })
    foreach ($name in $expected) {
        $id = Get-FileId $name
        $file = $doc.SelectSingleNode("//w:File[@Id='$id']", $ns)
        $parentId = if ($name.StartsWith('updater/')) { 'UpdaterFolder' } else { 'INSTALLFOLDER' }
        if ($file.GetAttribute('Name') -cne [IO.Path]::GetFileName($name) -or
            $file.ParentNode.ParentNode.GetAttribute('Id') -cne $parentId -or
            $file.ParentNode.GetAttribute('Bitness') -cne 'always64') { throw "Unexpected MSI target: $name" }
        $target = Join-Path $Destination $name
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
        [IO.File]::Copy((Join-Path $streams "File/$id"), $target)
    }
    $binaries = @($doc.SelectNodes('//w:Binary', $ns))
    Assert-FileSet @($binaries | ForEach-Object { $_.GetAttribute('Id') }) @('ReleaseGuard')
    $guard = Join-Path $Work 'ReleaseGuard.exe'
    [IO.File]::Copy((Join-Path $streams 'Binary/ReleaseGuard'), $guard)
    Assert-X64Executable $guard
    Test-ReleaseSignature $guard ''
}

if ($SigningVerifier) {
    if (!$MsiCatalog -or !$ZipCatalog) { throw 'Release verification requires both outer catalogs.' }
    Test-ReleaseSignature $MsiCatalog $msiPath
    Test-ReleaseSignature $ZipCatalog $zipPath
    Test-ReleaseSignature $msiPath ''
} elseif ($MsiCatalog -or $ZipCatalog) { throw 'Supply the signing verifier together with the outer catalogs.' }
$work = [IO.Directory]::CreateDirectory((Join-Path $packaging ("../../.ci-cache/verify-"+[guid]::NewGuid().ToString('N')))).FullName
try {
    $installed = Join-Path $work 'installed'
    $portable = Join-Path $work 'portable'
    Expand-KnownZip $zipPath $portable
    Expand-KnownMsi $msiPath $installed $work
    foreach ($kind in 'installed','portable') {
        $directory = Join-Path $work $kind
        Test-ReleaseSignature (Join-Path $directory $catalogName) (Join-Path $directory $manifestName)
        [void](Assert-PayloadManifest $directory $Version $kind $SourceCommit)
        foreach ($exe in $payloadPaths) {
            $executable = Join-Path $directory $exe
            Assert-X64Executable $executable
            Test-ReleaseSignature $executable ''
        }
    }
    foreach ($name in $payloadPaths) {
        if ((Get-FileHash (Join-Path $installed $name)).Hash -ne (Get-FileHash (Join-Path $portable $name)).Hash) {
            throw "Installed and portable bytes differ: $name"
        }
    }
    if ($SigningVerifier) { Write-Output "Verified signed MSI and ZIP for $Version at $SourceCommit." }
    else { Write-Output "Verified fixture MSI and ZIP structure and payload bytes for $Version. Signatures unchecked." }
} finally {
    $cache = [IO.Path]::GetFullPath((Join-Path $packaging '../../.ci-cache'))
    if ([IO.Path]::GetDirectoryName($work) -eq $cache -and [IO.Path]::GetFileName($work) -match '^verify-[0-9a-f]{32}$') {
        [IO.Directory]::Delete($work, $true)
    }
}
