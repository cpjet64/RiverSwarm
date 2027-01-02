#Requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(Mandatory)][string]$RiverSwarm,
    [Parameter(Mandatory)][string]$Qemu,
    [Parameter(Mandatory)][string]$RunDirectory,
    [Parameter(Mandatory)][ValidateSet('software', 'native')][string]$Accel,
    [Parameter(Mandatory, ParameterSetName = 'Install')][string]$MediaDirectory,
    [Parameter(ParameterSetName = 'Install')][switch]$KeepForHostRestart,
    [Parameter(Mandatory, ParameterSetName = 'Resume')][switch]$ResumeAfterHostRestart,
    [switch]$DiagnosticLog,
    [switch]$ConfirmDisposable
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Fixture.ps1"
. "$PSScriptRoot\GuestRuntime.ps1"
Assert-WindowsX64
if (-not $ConfirmDisposable) { throw 'This starts a real guest. Coordinate first and specify -ConfirmDisposable.' }

function Get-HostBootTime {
    return (Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().ToString('o')
}

function New-GuestReport($Config) {
    return [pscustomobject][ordered]@{
        schema = 'riverswarm.windows.alpine.v1'
        status = 'failed'
        stage = 'prepare'
        started_utc = [DateTime]::UtcNow.ToString('o')
        completed_utc = $null
        windows_boot_utc = $null
        restarted_windows_boot_utc = $null
        riverswarm_sha256 = Get-Sha256 $Config.Executable
        qemu_sha256 = Get-Sha256 $Config.Qemu
        installer = $null
        id = $null
        name = $Config.Name
        accel = $Config.Accel
        boots = @()
        deleted = $false
    }
}

function Start-GuestInstallation($Config, $Report, [string]$Directory) {
    $media = New-GuestMedia $MediaDirectory $Directory
    $Report.installer = $media | Select-Object IsoSha256, LoaderSha256, KernelSha256, InstallerSha256
    $Report.stage = 'create'
    $created = Invoke-RiverCommand $Config @('create', $Config.Name, '--cpus', '2', '--memory-mib',
        '768', '--disk-mib', '1024', '--accel', $Config.Accel)
    if ($created.id -cnotmatch '^[a-f0-9]{32}\z' -or $created.name -cne $Config.Name -or
        $created.state -cne 'stopped') { throw 'Unexpected identity or state from vm create.' }
    $Config.Id = $created.id
    $Report.id = $created.id
    Invoke-GuestBoot $Config $Report 'install' $media.Args
    Remove-GuestMedia $Directory
    # The following fresh processes receive only the VM ID. No external kernel or installer.
    Invoke-GuestBoot $Config $Report 'mutate'
    Invoke-GuestBoot $Config $Report 'verify'
    if ($Report.boots.Count -ne 3) { throw 'Incomplete install and persistence test.' }
}

function Resume-GuestVerification($Config, $Report, [string]$Directory) {
    $Report.stage = 'host-restart'
    $path = Get-LocalItemPath (Join-Path $Directory 'evidence.json') $false
    $prior = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
    if ($prior.schema -cne $Report.schema -or $prior.status -cne 'passed-kept' -or
        $prior.id -cnotmatch '^[a-f0-9]{32}\z' -or $prior.name -cnotmatch '^rsboot-[a-f0-9]{12}\z' -or
        $prior.accel -cne $Report.accel -or $prior.boots.Count -ne 3 -or $prior.deleted -or
        $prior.riverswarm_sha256 -cne $Report.riverswarm_sha256 -or
        $prior.qemu_sha256 -cne $Report.qemu_sha256) {
        throw 'Resume requires an intact retained test with the same binaries and accelerator.'
    }
    Assert-GuestSequence $prior.boots
    $newBoot = Get-HostBootTime
    if ([DateTimeOffset]$newBoot -le [DateTimeOffset]$prior.completed_utc -or
        [DateTimeOffset]$prior.completed_utc -le [DateTimeOffset]$prior.windows_boot_utc) {
        throw 'No intervening Windows reboot was established.'
    }
    $Config.Id = $prior.id
    $Config.Name = $prior.name
    $Config.Library = Get-LocalItemPath $Config.Library $true
    $Report.windows_boot_utc = $prior.windows_boot_utc
    $Report.restarted_windows_boot_utc = $newBoot
    $Report.id = $Config.Id
    $Report.name = $Config.Name
    $Report.installer = $prior.installer
    $Report.boots = @($prior.boots)
    Invoke-GuestBoot $Config $Report 'verify'
    if ($Report.boots.Count -ne 4) { throw 'Missing post-restart boot proof.' }
}

function Remove-TestGuest($Config, $Report) {
    Assert-GuestState $Config 'stopped'
    Invoke-RiverCommand $Config @('delete', $Config.Id, '--confirm', $Config.Id)
    if (@(Invoke-RiverCommand $Config @('list')).Count -ne 0) {
        throw 'Disposable VM library was not empty after deletion.'
    }
    $Report.deleted = $true
}

$binary = Get-LocalItemPath $RiverSwarm $false
$backend = Get-LocalItemPath $Qemu $false
if ($ResumeAfterHostRestart) {
    $run = Get-LocalItemPath $RunDirectory $true
    $file = Join-Path $run 'evidence-after-host-restart.json'
    if (Test-Path -LiteralPath $file) { throw 'Post-restart evidence already exists.' }
} else {
    $run = New-TestDirectory $RunDirectory
    $file = Join-Path $run 'evidence.json'
}
$config = @{
    Executable = $binary
    Qemu = $backend
    Library = Join-Path $run 'library'
    Name = 'rsboot-' + [Guid]::NewGuid().ToString('N').Substring(0, 12)
    Id = $null
    Diagnostics = $null
    Accel = $Accel.ToLowerInvariant()
}
if ($DiagnosticLog) {
    $config.Diagnostics = Join-Path $run ('progress-' + [Guid]::NewGuid().ToString('N') + '.log')
}
$report = New-GuestReport $config
try {
    if ($ResumeAfterHostRestart) {
        Resume-GuestVerification $config $report $run
    } else {
        if ($KeepForHostRestart) { $report.windows_boot_utc = Get-HostBootTime }
        Start-GuestInstallation $config $report $run
    }
    Assert-GuestSequence $report.boots
    if ($KeepForHostRestart) {
        $report.status = 'passed-kept'
    } else {
        $report.stage = 'delete'
        Remove-TestGuest $config $report
        $report.status = 'passed'
    }
    $report.stage = 'complete'
} finally {
    $report.completed_utc = [DateTime]::UtcNow.ToString('o')
    $json = ConvertTo-Json $report -Depth 6
    $writer = [IO.File]::Open($file, 'CreateNew', 'Write', 'None')
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        $writer.Write($bytes, 0, $bytes.Length)
    } finally { $writer.Dispose() }
    if (-not $ResumeAfterHostRestart -and $report.status -eq 'failed') {
        Remove-GuestMedia $run
    }
}
Write-Output $json
