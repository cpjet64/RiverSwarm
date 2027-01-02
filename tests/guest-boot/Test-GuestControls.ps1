#Requires -Version 5.1
# Only the disposable blank guest launched by this script may lose power.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RiverSwarm,
    [Parameter(Mandatory)][string]$Qemu,
    [Parameter(Mandatory)][string]$RunDirectory,
    [Parameter(Mandatory)][string]$MediaDirectory,
    [Parameter(Mandatory)][ValidateSet('software','native')][string]$Accel,
    [switch]$ConfirmDisposable
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Fixture.ps1"
. "$PSScriptRoot\GuestRuntime.ps1"
Assert-WindowsX64
if (-not $ConfirmDisposable) { throw 'Coordinate the test and pass -ConfirmDisposable.' }

function Wait-InstallerPrompt($Manager) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $total = 0
    do {
        $line = $Manager.StandardOutput.ReadLineAsync()
        $remaining = 120000 - $timer.ElapsedMilliseconds
        if ($remaining -le 0 -or -not $line.Wait([int]$remaining) -or $null -eq $line.Result) {
            throw 'No live installer prompt.'
        }
        $total += $line.Result.Length + 1
        if ($total -gt 4MB) { throw 'Unexpected serial volume.' }
    } until ($line.Result -ceq 'RS02 ready install')
    # Do not authorize partitioning. The installer is waiting for a challenge.
}

function Get-EngineProcess($Manager, $Config) {
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($Manager.Id)")
    $matchesExpected = @($children | Where-Object { $_.ExecutablePath -eq $Config.Qemu })
    if ($matchesExpected.Count -ne 1) { throw 'Cannot identify exactly one child engine.' }
    $child = $matchesExpected[0]
    $name = 'RiverSwarm-' + $Config.Id.Substring(0,8)
    $engine = if ($Config.Accel -eq 'native') { 'whpx' } else { 'tcg' }
    $line = $child.CommandLine
    if ($child.CreationDate -lt $Manager.StartTime -or $Manager.HasExited -or
        $line -notmatch "(?:^| )-name $name " -or $line -notmatch "(?:^| )-accel $engine " -or
        $line -notmatch '(?:^| )-nic none ' -or $line -notmatch '(?:^| )-display none ' -or
        $line -match '(?:^| )-(?:net|netdev|vnc|spice) ') {
        throw 'Unexpected child process identity or isolation settings.'
    }
    $process = Get-Process -Id $child.ProcessId -ErrorAction Stop
    if ($process.Path -ne $Config.Qemu -or
        [Math]::Abs(($process.StartTime - $child.CreationDate).TotalMilliseconds) -gt 1) {
        $process.Dispose()
        throw 'Engine identity changed.'
    }
    $null = $process.Handle
    return $process
}

function Assert-BlockedCommand($Config, [string[]]$Arguments) {
    $proc = Start-RiverProcess $Config $Arguments
    try {
        $stderr = $proc.StandardError.ReadToEndAsync()
        $stdout = $proc.StandardOutput.ReadToEndAsync()
        $proc.StandardInput.Close()
        if (-not $proc.WaitForExit(8000) -or $proc.ExitCode -eq 0 -or
            -not $stderr.Wait(1000) -or -not $stdout.Wait(1000) -or
            $stderr.Result -notmatch 'in use|Shut down the VM') {
            throw "Expected refusal of vm $($Arguments[0]) for a running disk."
        }
    } finally {
        if (-not $proc.HasExited) {
            $proc.Kill()
            if (-not $proc.WaitForExit(5000)) { throw 'Unexpected second supervisor still active.' }
        }
        $proc.Dispose()
    }
}

function Test-PowerControls($Manager, $Config) {
    Assert-BlockedCommand $Config @('run', $Config.Id)
    Assert-BlockedCommand $Config @('delete', $Config.Id, '--confirm', $Config.Id)
    Assert-GuestState $Config 'running'
    Invoke-RiverCommand $Config @('stop',$Config.Id)
    # The installer does not run an ACPI daemon. Remain up until explicit force.
    if ($Manager.WaitForExit(1500)) { throw 'An unanswered graceful stop turned into a power cut.' }
    Assert-GuestState $Config 'stopping'
    Invoke-RiverCommand $Config @('stop',$Config.Id,'--force')
    if (-not $Manager.WaitForExit(15000) -or $Manager.ExitCode -ne 0) {
        throw 'Explicit forced stop did not finish successfully.'
    }
    Assert-GuestState $Config 'stopped'
}

function Test-OwnerExit($Config, $Media, [bool]$Interrupt) {
    $proc = Start-RiverProcess $Config (@('run',$Config.Id) + $Media.Args)
    $engine = $null
    try {
        $errors = $proc.StandardError.ReadToEndAsync()
        Wait-InstallerPrompt $proc
        $tail = $proc.StandardOutput.ReadToEndAsync()
        $engine = Get-EngineProcess $proc $Config
        Assert-GuestState $Config 'running'
        if ($Interrupt) {
            # This handle belongs to the exact supervisor started above.
            $proc.Kill()
            if (-not $proc.WaitForExit(5000)) { throw 'Test manager did not terminate.' }
        } else {
            Test-PowerControls $proc $Config
        }
        if (-not $engine.WaitForExit(5000)) { throw 'Engine outlived the VM manager.' }
        if (-not $errors.Wait(1000) -or -not $tail.Wait(1000)) { throw 'Open child pipes.' }
        if ($Interrupt) { Assert-GuestState $Config 'failed' }
        return [pscustomobject]@{
            manager_pid = $proc.Id
            engine_pid = $engine.Id
            manager_interrupted = $Interrupt
            engine_exited = $true
        }
    } finally {
        try {
            Stop-GuestRun $Config $proc
        } finally {
            $proc.Dispose()
            if ($null -ne $engine) {
                if (-not $engine.HasExited) {
                    $engine.Kill()
                    if (-not $engine.WaitForExit(5000)) { throw 'Test engine did not terminate.' }
                }
                $engine.Dispose()
            }
        }
    }
}

$run = New-TestDirectory $RunDirectory
$config = @{
    Executable = Get-LocalItemPath $RiverSwarm $false
    Qemu = Get-LocalItemPath $Qemu $false
    Library = Join-Path $run 'library'
    Name = 'rsctrl-' + [Guid]::NewGuid().ToString('N').Substring(0,12)
    Id = $null
    Accel = $Accel.ToLowerInvariant()
}
try {
    $media = New-GuestMedia $MediaDirectory $run
    $vm = Invoke-RiverCommand $config @('create',$config.Name,'--cpus','2','--memory-mib','768',
        '--disk-mib','1024','--accel',$config.Accel)
    if ($vm.name -cne $config.Name -or $vm.id -cnotmatch '^[a-f0-9]{32}$') { throw 'Invalid new VM.' }
    $config.Id = $vm.id
    $control = Test-OwnerExit $config $media $false
    $crash = Test-OwnerExit $config $media $true
    Invoke-RiverCommand $config @('delete',$vm.id,'--confirm',$vm.id)
    if (@(Invoke-RiverCommand $config @('list')).Count -ne 0) { throw 'VM removal incomplete.' }
    $record = [ordered]@{
        status = 'passed'
        completed_utc = [DateTime]::UtcNow.ToString('o')
        riverswarm_sha256 = Get-Sha256 $config.Executable
        qemu_sha256 = Get-Sha256 $config.Qemu
        accel = $config.Accel
        id = $vm.id
        control = $control
        crash = $crash
        deleted = $true
    }
    $json = ConvertTo-Json $record -Depth 4
    [IO.File]::WriteAllText((Join-Path $run 'controls.json'),$json)
    Write-Output $json
} finally { Remove-GuestMedia $run }
