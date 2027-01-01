[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$SourceCommit,
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Zip,
    [switch]$Fixture
)
$packaging = Split-Path $PSScriptRoot -Parent
. (Join-Path $packaging 'Pair.ps1')
Assert-ReleaseVersion $Version
$setupPath = (Assert-PlainPath $Setup).FullName
$zipPath = (Assert-PlainPath $Zip).FullName
$base = "RiverSwarm-$Version-windows-x64"
if ($Fixture) { $base = 'Fixture-' + $base }
if ([IO.Path]::GetFileName($setupPath) -cne "$base-setup.exe" -or [IO.Path]::GetFileName($zipPath) -cne "$base.zip") {
    throw 'Unexpected release asset filenames.'
}
Assert-X64Executable $setupPath
$cache = [IO.Path]::GetFullPath((Join-Path $packaging '../../.ci-cache'))
$work = $null
$locks = [Collections.Generic.List[IDisposable]]::new()
$retain = $false
try {
    $inputs = @($setupPath,$zipPath)
    if (!$Fixture) { $inputs += @("$setupPath.cat","$zipPath.cat") }
    foreach ($inputFile in $inputs) {
        $item = Assert-PlainPath $inputFile
        $locks.Add($item.Open([IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read))
    }
    if (!$Fixture) {
        $verifier = Join-Path $packaging '../../ci/signing/verify-file.ps1'
        Invoke-ReleaseScript $verifier @{Path="$setupPath.cat"; Member=$setupPath}
        Invoke-ReleaseScript $verifier @{Path=$setupPath}
        Invoke-ReleaseScript $verifier @{Path="$zipPath.cat"; Member=$zipPath}
    }
    $work = [IO.Directory]::CreateDirectory((Join-Path $cache ('verify-'+[guid]::NewGuid().ToString('N')))).FullName
    $embedded = Join-Path $work 'installed.zip'
    Invoke-PackageTool 'setup_resources.py' @('extract',$setupPath,$embedded) 'Setup payload or application manifest verification failed.'
    foreach ($kind in 'installed','portable') {
        $archive = if ($kind -eq 'installed') { $embedded } else { $zipPath }
        Invoke-PackageTool 'extract_payload.py' @($archive,(Join-Path $work $kind)) "Invalid $kind release archive."
    }
    Assert-PairPayload (Join-Path $work 'installed') (Join-Path $work 'portable') $Version $SourceCommit -Fixture:$Fixture
} catch {
    $retain = Test-ReleaseStorageFailure $_.Exception
    throw
} finally {
    foreach ($lock in $locks) { $lock.Dispose() }
    if ($work -and !$retain -and [IO.Path]::GetDirectoryName($work) -eq $cache -and [IO.Path]::GetFileName($work) -match '^verify-[0-9a-f]{32}$') {
        [IO.Directory]::Delete($work, $true)
    }
}
Write-Output "Verified $base setup EXE, portable ZIP and matching payloads at $SourceCommit."
