[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PreviousMsi,
    [Parameter(Mandatory)][string]$TargetMsi,
    [Parameter(Mandatory)][string]$WorkDirectory,
    [switch]$DisposableMachine
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'MsiFixtureTools.ps1')
if (!$DisposableMachine -or ![Environment]::Is64BitProcess) { throw 'Run only in a disposable Windows x64 guest using a 64-bit user shell.' }
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if ($identity.IsSystem -or $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run in a non-elevated ordinary user profile.'
}
$oldMsi = (Resolve-Path -LiteralPath $PreviousMsi).Path
$newMsi = (Resolve-Path -LiteralPath $TargetMsi).Path
$engine = New-Object -ComObject WindowsInstaller.Installer
$old = Get-InstallerIdentity $engine $oldMsi
$new = Get-InstallerIdentity $engine $newMsi
if ($old.ProductCode -eq $new.ProductCode) { throw 'The test requires two distinct MSI releases.' }
$local = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
$application = Join-Path $local 'Programs\RiverSwarm'
$shortcut = Join-Path ([Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)) 'RiverSwarm.lnk'
$registration = 'HKCU:\Software\RiverSwarm\Installer'
$scratch = [IO.Path]::GetFullPath($WorkDirectory)
foreach ($path in $registration,$shortcut,$application,$scratch) {
    if (Test-Path -LiteralPath $path) { throw "Use a fresh disposable user/profile and work directory: $path" }
}
[void][IO.Directory]::CreateDirectory($scratch)
$transform = New-FailingTransform $engine $newMsi $scratch
Invoke-MsiTest '01-install' @('/i', ('"'+$oldMsi+'"'))
Assert-InstalledVersion $old.RIVERSWARM_RELEASE_VERSION $old.ProductCode
$sentinels = @{}
$id = [guid]::NewGuid().ToString('N')
foreach ($path in (Join-Path $application 'custom\operator.dat'), (Join-Path $local "RiverSwarm\fixture-$id\saved.vm")) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    $sentinels[$path] = "user-data-$id"
    [IO.File]::WriteAllText($path, $sentinels[$path])
}
$baseline = @{}
foreach ($file in Get-ChildItem -LiteralPath $application -Recurse -File) {
    $baseline[$file.FullName] = (Get-FileHash -LiteralPath $file.FullName).Hash
}
$lock = [IO.File]::Open((Join-Path $application '.riverswarm-session.lock'), 'OpenOrCreate','ReadWrite','Read')
try {
    Invoke-BusyMsiTest '02-busy-upgrade' @('/i', ('"'+$newMsi+'"')) 'GuardNew'
    Assert-InstalledVersion $old.RIVERSWARM_RELEASE_VERSION $old.ProductCode
    Assert-Preserved
    Invoke-BusyMsiTest '03-busy-remove' @('/x', $old.ProductCode) 'GuardMaintenance'
    Assert-InstalledVersion $old.RIVERSWARM_RELEASE_VERSION $old.ProductCode
    Assert-Preserved
    Invoke-BusyMsiTest '04-busy-repair' @('/fomus', $old.ProductCode) 'GuardMaintenance'
} finally { $lock.Dispose() }
Assert-InstalledVersion $old.RIVERSWARM_RELEASE_VERSION $old.ProductCode
Assert-Preserved
Invoke-MsiTest '05-rollback' @('/i', ('"'+$newMsi+'"'), ('TRANSFORMS="'+$transform+'"')) 1603
$log = Get-Content -LiteralPath (Join-Path $scratch '05-rollback.log') -Raw
if ($log -notmatch 'Action start [^\r\n]*RiverSwarmTestAbort' -or $log -notmatch 'RIVERSWARM_LATE_FAILURE_FIXTURE') {
    throw 'The injected failure after RemoveExistingProducts did not run.'
}
Assert-InstalledVersion $old.RIVERSWARM_RELEASE_VERSION $old.ProductCode
if ($engine.ProductState($new.ProductCode) -eq 5) { throw 'Failed target remained registered.' }
foreach ($entry in $baseline.GetEnumerator()) {
    if ((Get-FileHash -LiteralPath $entry.Key).Hash -ne $entry.Value) { throw "Rollback lost bytes: $($entry.Key)" }
}
Assert-Preserved
Invoke-MsiTest '06-upgrade' @('/i', ('"'+$newMsi+'"'))
Assert-InstalledVersion $new.RIVERSWARM_RELEASE_VERSION $new.ProductCode
if ($engine.ProductState($old.ProductCode) -eq 5) { throw 'Previous product remained installed.' }
Assert-Preserved
Invoke-MsiTest '07-downgrade' @('/i', ('"'+$oldMsi+'"')) 1603
Assert-InstalledVersion $new.RIVERSWARM_RELEASE_VERSION $new.ProductCode
Test-RegisteredRepair $new.ProductCode
Assert-InstalledVersion $new.RIVERSWARM_RELEASE_VERSION $new.ProductCode
Invoke-MsiTest '09-uninstall' @('/x', $new.ProductCode)
if ((Test-Path -LiteralPath $shortcut) -or $engine.ProductState($new.ProductCode) -eq 5) { throw 'Uninstall left the product registered.' }
$remaining = Get-ItemProperty -LiteralPath $registration -ErrorAction SilentlyContinue
if ($remaining.Version -or $remaining.Directory -or (Test-Path -LiteralPath "$registration\Maintenance")) { throw 'Stale install identity.' }
foreach ($name in 'riverswarm.exe','riverswarm-desktop.exe','updater\riverswarm-update.exe','riverswarm-package.json','riverswarm-package.cat') {
    if (Test-Path -LiteralPath (Join-Path $application $name)) { throw "Uninstall left payload: $name" }
}
Assert-Preserved
Write-Output "MSI lifecycle passed for $($old.RIVERSWARM_RELEASE_VERSION) to $($new.RIVERSWARM_RELEASE_VERSION). Logs in $scratch"
