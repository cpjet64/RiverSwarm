function Get-MsiValue($Db, [string]$Sql, [switch]$Integer) {
    $view = $Db.OpenView($Sql)
    try {
        [void]$view.Execute()
        $record = $view.Fetch()
        if (!$record) { throw "Missing MSI result: $Sql" }
        if ($Integer) { return $record.IntegerData(1) }
        return $record.StringData(1)
    } finally { [void]$view.Close() }
}

function Add-MsiRow($Db, [string]$Sql) {
    $view = $Db.OpenView($Sql)
    try { [void]$view.Execute() } finally { [void]$view.Close() }
}

function Get-InstallerIdentity($Installer, [string]$Msi) {
    $db = $Installer.OpenDatabase($Msi, 0)
    $id = @{}
    foreach ($property in 'ProductCode','UpgradeCode','RIVERSWARM_RELEASE_VERSION','ProductName','Manufacturer') {
        $sql = 'SELECT `Value` FROM `Property` WHERE `Property` = ''{0}''' -f $property
        $id[$property] = Get-MsiValue $db $sql
    }
    if ([guid]$id.UpgradeCode -ne [guid]'A4316532-59F4-4740-90EA-B1EE4DB5C493' -or
        $id.ProductName -cne 'RiverSwarm' -or $id.Manufacturer -cne 'RiverSwarm') { throw 'Unexpected MSI family.' }
    return $id
}

function New-FailingTransform($Installer, [string]$Msi, [string]$Work) {
    $altered = Join-Path $Work 'rollback-fixture.msi'
    $transform = Join-Path $Work 'intentional-failure.mst'
    [IO.File]::Copy($Msi, $altered)
    $original = $Installer.OpenDatabase($Msi, 0)
    $db = $Installer.OpenDatabase($altered, 1)
    $sql = 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''{0}'''
    $oldRemoval = Get-MsiValue $db ($sql -f 'RemoveExistingProducts') -Integer
    $installExecute = Get-MsiValue $db ($sql -f 'InstallExecute') -Integer
    $finalize = Get-MsiValue $db ($sql -f 'InstallFinalize') -Integer
    $position = [Math]::Max($oldRemoval, $installExecute) + 1
    if ($position -ge $finalize) { throw 'No slot to inject a late rollback after removal.' }
    Add-MsiRow $db 'INSERT INTO `CustomAction` (`Action`, `Type`, `Target`) VALUES (''RiverSwarmTestAbort'', 19, ''RIVERSWARM_LATE_FAILURE_FIXTURE'')'
    $sequence = 'INSERT INTO `InstallExecuteSequence` (`Action`, `Sequence`) VALUES (''RiverSwarmTestAbort'', {0})'
    Add-MsiRow $db ($sequence -f $position)
    [void]$db.Commit()
    [void]$db.GenerateTransform($original, $transform)
    [void]$db.CreateTransformSummaryInfo($original, $transform, 0, 0)
    if (!(Test-Path -LiteralPath $transform -PathType Leaf)) { throw 'Failed to generate the rollback test transform.' }
    return $transform
}

function Invoke-MsiTest([string]$Name, [string[]]$Arguments, [int]$Expected = 0) {
    $log = Join-Path $scratch "$Name.log"
    $argsText = ($Arguments -join ' ') + ' /qn /norestart /L*V "' + $log + '"'
    $proc = Start-Process -FilePath (Join-Path ([Environment]::SystemDirectory) 'msiexec.exe') -ArgumentList $argsText -WindowStyle Hidden -Wait -PassThru
    if ($proc.ExitCode -ne $Expected) { throw "$Name returned $($proc.ExitCode), expected $Expected. Log: $log" }
    Write-Output "$Name returned $Expected"
}

function Invoke-BusyMsiTest([string]$Name, [string[]]$Arguments, [string]$Guard) {
    Invoke-MsiTest $Name $Arguments 1603
    $log = [IO.File]::ReadAllText((Join-Path $scratch "$Name.log"))
    $action = [regex]::Escape($Guard)
    $executed = "Executing op: CustomActionSchedule\(Action=$action,"
    $failed = "CustomAction $action returned actual error code [1-9][0-9]*\b|1:\s*1722\s+2:\s*$action\b"
    if ($log -notmatch $executed -or $log -notmatch $failed) {
        throw "Missing evidence that the executing $Guard action refused $Name."
    }
}

function Test-RegisteredRepair([string]$ProductCode) {
    # The cached product's repair must actually restore a missing, package-owned file.
    $cli = Join-Path $application 'riverswarm.exe'
    $prior = (Get-FileHash -LiteralPath $cli).Hash
    $backup = Join-Path $scratch 'pre-repair-riverswarm.exe'
    [IO.File]::Move($cli, $backup)
    try {
        Invoke-MsiTest '08-repair' @('/fomus', $ProductCode)
        if (!(Test-Path -LiteralPath $cli -PathType Leaf) -or (Get-FileHash -LiteralPath $cli).Hash -ne $prior) {
            throw 'Registered repair failed to restore the package-owned CLI bytes.'
        }
    } finally {
        if (![IO.File]::Exists($cli)) { [IO.File]::Move($backup, $cli) }
    }
}

function Assert-InstalledVersion([string]$Version, [string]$ProductCode) {
    $state = $engine.ProductState($ProductCode)
    $registered = Get-ItemProperty -LiteralPath $registration
    if ($registered.Version -cne $Version -or $registered.Directory.TrimEnd('\') -ine $application -or
        $state -ne 5) { throw "Incorrect registration for $Version, Windows Installer product state $state." }
    if (Test-Path -LiteralPath "$registration\Maintenance") { throw 'Maintenance marker was left active.' }
    $info = Get-Content -LiteralPath (Join-Path $application 'riverswarm-package.json') -Raw | ConvertFrom-Json
    if ($info.version -cne $Version -or $info.kind -cne 'installed') { throw 'Incorrect installed manifest.' }
    foreach ($file in $info.files) {
        if ((Get-FileHash -LiteralPath (Join-Path $application $file.path)).Hash -ine $file.sha256) {
            throw "Installed payload mismatch: $($file.path)"
        }
    }
    if (!(Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw 'Start menu shortcut missing.' }
}

function Assert-Preserved {
    foreach ($entry in $sentinels.GetEnumerator()) {
        if ([IO.File]::ReadAllText($entry.Key) -cne $entry.Value) { throw "User data changed: $($entry.Key)" }
    }
}
