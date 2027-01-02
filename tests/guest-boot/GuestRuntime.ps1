# Black-box child processes. Never log unfiltered serial data, stderr, or environment variables.
function Start-RiverProcess($Config, [string[]]$Arguments) {
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $Config.Executable
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables['RIVERSWARM_HOME'] = $Config.Library
    $start.EnvironmentVariables['RIVERSWARM_QEMU'] = $Config.Qemu
    $quoted = foreach ($arg in $Arguments) {
        # Only switches, controlled text and regular file paths. No shell expansion.
        if ($arg -match '["\x00\r\n]|\\$') { throw 'Invalid test argument.' }
        '"' + $arg + '"'
    }
    $start.Arguments = 'vm ' + ($quoted -join ' ')
    return [Diagnostics.Process]::Start($start)
}

function Invoke-RiverCommand($Config, [string[]]$Arguments) {
    $proc = Start-RiverProcess $Config $Arguments
    try {
        $stderr = $proc.StandardError.ReadToEndAsync()
        $stdout = $proc.StandardOutput.ReadToEndAsync()
        $proc.StandardInput.Close()
        if (-not $proc.WaitForExit(20000)) { throw "vm $($Arguments[0]) timed out." }
        if (-not $stdout.Wait(2000) -or -not $stderr.Wait(2000) -or $proc.ExitCode -ne 0) {
            throw "vm $($Arguments[0]) failed."
        }
        if ($Arguments[0] -in @('create', 'show', 'list')) {
            if ($Arguments[0] -eq 'list' -and $stdout.Result -notmatch '^\s*\[') {
                throw 'vm list did not return an array.'
            }
            try { return ($stdout.Result | ConvertFrom-Json -ErrorAction Stop) }
            catch { throw "vm $($Arguments[0]) did not return JSON." }
        }
    } finally {
        if (-not $proc.HasExited) {
            $proc.Kill()
            if (-not $proc.WaitForExit(5000)) { throw 'VM control process did not terminate.' }
        }
        $proc.Dispose()
    }
}

function Assert-GuestState($Config, [string]$State) {
    $current = Invoke-RiverCommand $Config @('show', $Config.Id)
    if ($current.id -cne $Config.Id -or $current.name -cne $Config.Name -or
        $current.cpus -ne 2 -or $current.memory_mib -ne 768 -or $current.disk_mib -ne 1024 -or
        $current.accel -cne $Config.Accel -or $current.state -cne $State) {
        throw "VM identity, configuration or $State state did not match."
    }
}

function Stop-GuestRun($Config, $Process) {
    if ($Process.HasExited) { return }
    try { Invoke-RiverCommand $Config @('stop', $Config.Id, '--force') }
    catch { if ($Process.HasExited) { return } }
    if ($Process.WaitForExit(15000)) { return }
    # A wedged CLI must not strand its own QEMU on the test host.
    $children = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($Process.Id)"
    foreach ($child in $children) {
        if ($child.ExecutablePath -ne $Config.Qemu -or $child.CreationDate -lt $Process.StartTime) {
            continue
        }
        $backend = Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue
        if ($null -ne $backend -and $backend.Path -eq $Config.Qemu -and
            [Math]::Abs(($child.CreationDate - $backend.StartTime).TotalMilliseconds) -lt 1) {
            $backend.Kill()
            if (-not $backend.WaitForExit(5000)) { throw 'Owned backend did not stop.' }
        }
    }
    if (-not $Process.WaitForExit(5000)) {
        $Process.Kill()
        if (-not $Process.WaitForExit(5000)) { throw 'Owned VM command did not stop.' }
    }
    throw 'Forced process cleanup after vm stop failed. Inspect the disposable library.'
}

function ConvertFrom-GuestProof([string]$Line, [string]$Phase, [string]$Nonce) {
    $uuid = '[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}'
    $sha = '[a-f0-9]{64}'
    if ($Line -cnotmatch "^RS02 proof (install|mutate|verify) ([a-f0-9]{12}) ($uuid) ($sha) ($sha|-)\z") {
        throw 'Malformed guest proof.'
    }
    if ($Matches[1] -cne $Phase -or $Matches[2] -cne $Nonce) {
        throw 'Stale challenge response or wrong guest phase.'
    }
    return [pscustomobject]@{
        phase = $Phase
        boot_id = $Matches[3]
        first_sha256 = $Matches[4]
        second_sha256 = $Matches[5]
    }
}

function Assert-GuestSequence([object[]]$Boots) {
    $phases = @('install', 'mutate', 'verify', 'verify')
    if ($Boots.Count -lt 1 -or $Boots.Count -gt $phases.Count) { throw 'Unexpected boot count.' }
    $seen = @{}
    for ($i = 0; $i -lt $Boots.Count; $i++) {
        $boot = $Boots[$i]
        if ($boot.phase -cne $phases[$i] -or $seen.ContainsKey($boot.boot_id)) {
            throw 'Unexpected phase or duplicate kernel boot ID.'
        }
        $seen[$boot.boot_id] = $true
        if ($boot.first_sha256 -cnotmatch '^[a-f0-9]{64}\z' -or
            $boot.first_sha256 -cne $Boots[0].first_sha256) {
            throw 'First guest payload did not persist.'
        }
        if ($i -eq 0) {
            if ($boot.second_sha256 -cne '-') { throw 'New disk already contained the second payload.' }
        } elseif ($boot.second_sha256 -cnotmatch '^[a-f0-9]{64}\z' -or
            $boot.second_sha256 -ceq $boot.first_sha256 -or
            $boot.second_sha256 -cne $Boots[1].second_sha256) {
            throw 'Second guest payload did not persist independently.'
        }
    }
}

function Send-SerialLine($Process, [string]$Value) {
    $bytes = [Text.Encoding]::ASCII.GetBytes($Value + "`n")
    $pipe = $Process.StandardInput.BaseStream
    $pipe.Write($bytes, 0, $bytes.Length)
    $pipe.Flush()
}

function Read-GuestProof($Process, $Config, $Report, [string]$Phase, [int]$Seconds) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $nonce = [Guid]::NewGuid().ToString('N').Substring(0, 12)
    $ready = $false
    $volume = 0
    $Report.stage = "$Phase-startup"
    while ($true) {
        $pending = $Process.StandardOutput.ReadLineAsync()
        $remaining = $Seconds * 1000 - $watch.ElapsedMilliseconds
        if ($remaining -le 0 -or -not $pending.Wait([int]$remaining)) {
            throw "Timed out during $($Report.stage)."
        }
        $line = $pending.Result
        if ($null -eq $line) { throw 'Guest serial channel ended without proof.' }
        $volume += $line.Length + 1
        if ($volume -gt 4MB) { throw 'Unexpected serial volume.' }
        if ($line -cmatch '^RS02 failed (userspace|challenge|blank|partition|packages|bootloader|mount|payload|flush|shutdown)$') {
            $Report.stage = "$Phase-$($Matches[1])"
            throw "The Linux guest failed during $($Report.stage)."
        }
        if ($line -match 'Kernel panic|emergency recovery shell|Mounting .* failed') {
            $Report.stage = "$Phase-linux-failure"
            throw 'Linux reported a boot failure.'
        }
        if ($line -cnotmatch '^RS02 ') { continue }
        if (-not $ready) {
            if ($line -cne "RS02 ready $Phase") { throw 'Wrong readiness message from the guest.' }
            $Report.stage = "$Phase-running"
            Assert-GuestState $Config 'running'
            Send-SerialLine $Process $nonce
            $ready = $true
            $Report.stage = "$Phase-challenge"
            continue
        }
        $record = ConvertFrom-GuestProof $line $Phase $nonce
        Assert-GuestSequence (@($Report.boots) + @($record))
        $Report.stage = "$Phase-poweroff"
        Send-SerialLine $Process 'off'
        return $record
    }
}

function Invoke-GuestBoot($Config, $Report, [string]$Phase, [string[]]$Media = @()) {
    if (($Phase -ceq 'install') -ne ($Media.Count -gt 0)) { throw 'Invalid media for boot phase.' }
    Assert-GuestState $Config 'stopped'
    $seconds = if ($Phase -eq 'install') { 300 } else { 160 }
    $session = [Diagnostics.Stopwatch]::StartNew()
    $proc = Start-RiverProcess $Config (@('run', $Config.Id) + $Media)
    try {
        $errors = $proc.StandardError.ReadToEndAsync()
        $proof = Read-GuestProof $proc $Config $Report $Phase $seconds
        $rest = $proc.StandardOutput.ReadToEndAsync()
        if (-not $proc.WaitForExit(30000) -or -not $errors.Wait(2000) -or
            -not $rest.Wait(2000) -or $proc.ExitCode -ne 0) {
            throw 'Guest did not power off cleanly.'
        }
        $accel = if ($Config.Accel -eq 'native') { 'whpx' } else { 'tcg' }
        if ($errors.Result -cnotmatch "(?m)^RiverSwarm: accelerator=$accel\r?$" -or
            $rest.Result -cmatch '(?m)^RS02 ') {
            throw 'Unexpected accelerator or extra proof output.'
        }
        $Report.stage = "$Phase-stopped"
        Assert-GuestState $Config 'stopped'
        $proof | Add-Member NoteProperty accelerator $accel
        $proof | Add-Member NoteProperty disk_only ($Media.Count -eq 0)
        $proof | Add-Member NoteProperty cli_pid $proc.Id
        $proof | Add-Member NoteProperty elapsed_ms $session.ElapsedMilliseconds
        $Report.boots = @($Report.boots) + @($proof)
    } finally {
        try { Stop-GuestRun $Config $proc } finally { $proc.Dispose() }
    }
}
