# Each command gets its own stdout, stderr and return-code evidence under the fresh phase directory.
function Invoke-LifecycleSetup([string]$Label, [string]$Exe, $Receipt, [string[]]$Options, [int]$Expected = 0) {
    Assert-PlainLocation $Exe
    if ((Get-FileHash -LiteralPath $Exe).Hash -ine $Receipt.setup_sha256) { throw "Unexpected executable for $Label." }
    $stdout = Join-Path $run "$Label.stdout.txt"
    $stderr = Join-Path $run "$Label.stderr.txt"
    $argsText = ($Options + '--quiet') -join ' '
    $process = Start-Process -FilePath $Exe -ArgumentList $argsText -WorkingDirectory $run -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $result = [ordered]@{ step=$Label; arguments=$argsText; sha256=$Receipt.setup_sha256; exit=$process.ExitCode; expected=$Expected }
    Write-RunJson (Join-Path $run "$Label.json") $result
    if ($process.ExitCode -ne $Expected) { throw "$Label returned $($process.ExitCode), expected $Expected. See $stderr." }
    Write-Output "$Label returned $Expected."
}

function Get-ProbeFiles($Layout, [string]$Id) {
    if ($Id -cnotmatch '\A[a-f0-9]{32}\z') { throw 'Invalid fixture identity.' }
    return @(
        (Join-Path $Layout.Root "operator-$Id.dat"),
        (Join-Path $Layout.Root "updater\custom-$Id.bin"),
        (Join-Path $Layout.Root "local-resources-$Id\resource.dat"),
        (Join-Path $Layout.Root "cuda\local-$Id.dll"),
        (Join-Path $Layout.Root "d3dlayers\local-$Id.dll"),
        (Join-Path $Layout.Data "lifecycle-$Id\saved-vm-state.bin")
    )
}

function New-DataProbes {
    $index = 0
    foreach ($file in Get-ProbeFiles $layout $fixture.probe_id) {
        Assert-PlainLocation $file
        $dir = [IO.Path]::GetDirectoryName($file)
        [void][IO.Directory]::CreateDirectory($dir)
        $stream = [IO.File]::Open($file,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
        try {
            $bytes = [Text.Encoding]::UTF8.GetBytes("RiverSwarm fixture $($fixture.probe_id) $index")
            $stream.Write($bytes,0,$bytes.Length)
        } finally { $stream.Dispose() }
        $index++
    }
}

function Assert-DataProbes {
    $index = 0
    foreach ($file in Get-ProbeFiles $layout $fixture.probe_id) {
        Assert-PlainLocation $file
        $expected = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("RiverSwarm fixture $($fixture.probe_id) $index"))
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($file)) -cne $expected) { throw "Operator data changed: $file" }
        $index++
    }
}

function Assert-PayloadShape($Snapshot, [switch]$WithProbes) {
    $names = @($payloadNames) + $setupName + $lockName
    if ($WithProbes) {
        foreach ($f in Get-ProbeFiles $layout $fixture.probe_id) {
            if ($f.StartsWith($layout.Root+'\',[StringComparison]::OrdinalIgnoreCase)) {
                $names += $f.Substring($layout.Root.Length+1).Replace('\','/')
            }
        }
    }
    if ($Snapshot.files.Count -ne $names.Count -or @($Snapshot.files.Keys | Where-Object { $_ -cnotin $names }).Count) {
        throw 'Unexpected files in the installation directory.'
    }
}

function Assert-NoRegistration($Layout) {
    if ($null -ne (Read-LifecycleRegistration $Layout) -or (Test-Path -LiteralPath $Layout.Shortcut)) {
        throw "Uninstall entry or shortcut remains in the $($Layout.Scope) scope."
    }
    foreach ($n in (@($payloadNames) + $setupName + $lockName)) {
        if (Test-Path -LiteralPath (Join-Path $Layout.Root $n)) { throw "Owned file remains: $n" }
    }
}

function Wait-Removed([switch]$WithProbes) {
    # Windows may hold the executing cached image until its cleanup helper completes.
    $until = [DateTime]::UtcNow.AddSeconds(20)
    $ownedPaths = @($layout.Shortcut) + @(foreach ($file in (@($payloadNames) + $setupName + $lockName)) {
        Join-Path $layout.Root $file
    })
    while ([DateTime]::UtcNow -lt $until) {
        $ownedLeft = @($ownedPaths | Where-Object { Test-Path -LiteralPath $_ })
        if (!$ownedLeft.Count -and $null -eq (Read-LifecycleRegistration $layout)) { break }
        Start-Sleep -Milliseconds 200
    }
    Assert-NoRegistration $layout
    $remaining = @(Get-ListedFiles $layout.Root)
    if ($WithProbes) {
        Assert-DataProbes
        $inside = @((Get-ProbeFiles $layout $fixture.probe_id) | Where-Object { $_.StartsWith($layout.Root+'\',[StringComparison]::OrdinalIgnoreCase) })
        $relative = @($inside | ForEach-Object { $_.Substring($layout.Root.Length+1).Replace('\','/') })
        if ($remaining.Count -ne $relative.Count -or @($remaining | Where-Object { $_ -cnotin $relative }).Count) {
            throw 'Unexpected residual files after uninstall.'
        }
    } elseif ($remaining.Count) { throw 'Clean uninstall left files behind.' }
}

function Assert-Unchanged($Baseline, [string]$Event) {
    Assert-SameSnapshot $Baseline (Get-Snapshot $layout) $Event
    Assert-DataProbes
    Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) "$Event, opposite scope"
}

function Test-Refusals($Previous) {
    $current = $fixture.previous
    $next = $fixture.target
    $upgrade = @('--scope',$Scope,'--update-from',$current.version,'--expected-version',$next.version)
    $handle = [IO.File]::Open((Join-Path $layout.Root $lockName),'Open','Read','Read')
    try {
        Invoke-LifecycleSetup 'busy-update' $targetDownload $next $upgrade 1618
        Assert-Unchanged $Previous 'busy update'
        Invoke-LifecycleSetup 'busy-repair' $cacheExe $current @('--scope',$Scope,'--repair') 1618
        Assert-Unchanged $Previous 'busy repair'
        $arpArgs = @(Get-UninstallArgs $layout (Read-LifecycleRegistration $layout))
        Invoke-LifecycleSetup 'busy-uninstall' $cacheExe $current $arpArgs 1618
        Assert-Unchanged $Previous 'busy uninstall'
    } finally { $handle.Dispose() }
    # Replace-file on the existing link must fail at the final shortcut step. Reads and writes remain shareable.
    $handle = [IO.File]::Open($layout.Shortcut,'Open','Read','ReadWrite')
    try { Invoke-LifecycleSetup 'late-shortcut-rollback' $targetDownload $next $upgrade 5104 }
    finally { $handle.Dispose() }
    Assert-Unchanged $Previous 'late shortcut failure'
}

function Test-CachedRepair {
    $current = $fixture.target
    foreach ($inputPair in @(@($previousDownload,$fixture.previous),@($targetDownload,$current))) {
        $file = $inputPair[0]
        if ((Get-FileHash -LiteralPath $file).Hash -ine $inputPair[1].setup_sha256) { throw 'Unexpected fixture download.' }
        [IO.File]::Delete($file)
        if (Test-Path -LiteralPath $file) { throw 'Fixture download remains.' }
    }
    $cli = Join-Path $layout.Root 'riverswarm.exe'
    $before = (Get-FileHash -LiteralPath $cli).Hash
    $saved = Join-Path $run 'pre-repair-cli.bin'
    [IO.File]::Move($cli,$saved)
    try {
        Invoke-LifecycleSetup 'repair-offline' $cacheExe $current @('--scope',$Scope,'--repair')
        if ((Get-FileHash -LiteralPath $cli).Hash -ne $before) { throw 'Repair did not restore the missing CLI byte for byte.' }
    } finally {
        if (![IO.File]::Exists($cli)) { [IO.File]::Move($saved,$cli) }
    }
    Assert-DataProbes
    Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) 'cached repair, opposite scope'
}

function Test-Upgrade {
    $current = $fixture.previous
    $next = $fixture.target
    $old = Read-RunJson (Join-Path $work 'previous-state.json')
    Assert-Unchanged $old 'entry to upgrade'
    Test-Refusals $old
    # An open session in a coexisting installation must allow this copy's upgrade.
    $otherSession = $null
    try {
        if ($peerBefore.registration) {
            $otherSession = [IO.File]::Open((Join-Path $peer.Root $lockName),'Open','Read','Read')
        }
        Invoke-LifecycleSetup 'upgrade' $targetDownload $next @('--scope',$Scope,'--update-from',$current.version,'--expected-version',$next.version)
    } finally { if ($otherSession) { $otherSession.Dispose() } }
    $upgraded = Get-Snapshot $layout
    Assert-Installed $layout $next $upgraded
    Assert-PayloadShape $upgraded -WithProbes
    Assert-DataProbes
    Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) 'successful upgrade, opposite scope'
    Invoke-LifecycleSetup 'decline-downgrade' $previousDownload $current @('--scope',$Scope,'--update-from',$next.version,'--expected-version',$current.version) 1638
    Assert-Unchanged $upgraded 'refused downgrade'
    Test-CachedRepair
    $repaired = Get-Snapshot $layout
    Assert-Installed $layout $next $repaired
    Assert-PayloadShape $repaired -WithProbes
    Write-RunJson (Join-Path $work 'target-state.json') $repaired
}
