<#
.SYNOPSIS
Exercise signed setup packages in two interactive profiles on a disposable Windows x64 machine.
.DESCRIPTION
Prepare each scope using New-Fixture.ps1. Run user phases as the limited user and system phases
as the elevated administrator. Run CleanCycle in each scope first. Then open each previous download
from the corresponding account's ordinary Explorer session, choose its scope, and approve the
All users elevation prompt. Run CapturePrevious in each test shell. InstallPrevious automates
installation and capture for runs that do not exercise the setup dialog.
Run CheckPair as the limited user with -UserState Previous -SystemState Previous. Run user Exercise,
then CheckPair Target/Previous. Run system Exercise, then CheckPair Target/Target. Run user Remove,
then CheckPair Removed/Target. Finally run system Remove, then CheckPair Removed/Removed.
Each invocation uses the same -Scope, -WorkDirectory and -DisposableMachine as its fixture.
Keep the work directories for per-phase results, executable hashes and expected return codes.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('user','system')][string]$Scope,
    [Parameter(Mandatory)][string]$WorkDirectory,
    [Parameter(Mandatory)][ValidateSet('CleanCycle','InstallPrevious','CapturePrevious','Exercise','Remove','CheckPair')][string]$Phase,
    [ValidateSet('Previous','Target','Removed')][string]$UserState,
    [ValidateSet('Previous','Target','Removed')][string]$SystemState,
    [switch]$DisposableMachine
)
$ErrorActionPreference = 'Stop'
$Scope = $Scope.ToLowerInvariant()
. (Join-Path $PSScriptRoot 'LifecycleState.ps1')
. (Join-Path $PSScriptRoot 'LifecycleActions.ps1')
$sid = Assert-LifecycleToken $DisposableMachine $Scope
$work = (Resolve-Path -LiteralPath $WorkDirectory).Path
Assert-PlainLocation $work
$fixture = Read-RunJson (Join-Path $work 'fixture.json')
if ($fixture.format -ne 1 -or $fixture.scope -cne $Scope -or $fixture.owner -ne $sid -or
    $fixture.probe_id -cnotmatch '\A[0-9a-f]{32}\z') { throw 'Use the fixture owner and original scope.' }
foreach ($r in $fixture.previous,$fixture.target) {
    if ($r.version -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?\z') { throw 'Invalid fixture release.' }
}
$layout = Get-LifecycleLayout $Scope
$peer = if ($Scope -eq 'user') { Get-LifecycleLayout 'system' } else { Get-LifecycleLayout 'user' }
$previousDownload = Join-Path $work 'downloads\previous\riverswarm-setup.exe'
$targetDownload = Join-Path $work 'downloads\target\riverswarm-setup.exe'
$cacheExe = Join-Path $layout.Root $setupName
$run = [IO.Directory]::CreateDirectory((Join-Path $work ("$Phase-"+[guid]::NewGuid().ToString('N')))).FullName

function Assert-EmptyScope {
    Assert-NoRegistration $layout
    if (@(Get-ListedFiles $layout.Root).Count) { throw 'Existing application data in a fresh-install test scope.' }
}

function Test-CleanCycle {
    Assert-EmptyScope
    Invoke-LifecycleSetup 'fresh-install' $previousDownload $fixture.previous @('--scope',$Scope)
    $initial = Get-Snapshot $layout
    Assert-Installed $layout $fixture.previous $initial
    Assert-PayloadShape $initial
    Invoke-LifecycleSetup 'fresh-uninstall' $cacheExe $fixture.previous @(Get-UninstallArgs $layout $initial.registration)
    Wait-Removed
    Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) 'clean cycle, opposite scope'
}

function Save-PreviousInstallation {
    $stateFile = Join-Path $work 'previous-state.json'
    if (Test-Path -LiteralPath $stateFile) { throw 'Previous installation was already captured.' }
    $initial = Get-Snapshot $layout
    Assert-Installed $layout $fixture.previous $initial
    Assert-PayloadShape $initial
    New-DataProbes
    $state = Get-Snapshot $layout
    Assert-PayloadShape $state -WithProbes
    Assert-DataProbes
    Write-RunJson $stateFile $state
}

function Test-Removal {
    $baseline = Read-RunJson (Join-Path $work 'target-state.json')
    Assert-Unchanged $baseline 'entry to uninstall'
    if ((Test-Path -LiteralPath $previousDownload) -or (Test-Path -LiteralPath $targetDownload)) {
        throw 'Original setup downloads still present at cached uninstall.'
    }
    $registration = Read-LifecycleRegistration $layout
    Invoke-LifecycleSetup 'cached-uninstall' $cacheExe $fixture.target @(Get-UninstallArgs $layout $registration)
    Wait-Removed -WithProbes
    Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) 'uninstall, opposite scope'
}

function Test-Pair {
    if ($Scope -ne 'user' -or !$UserState -or !$SystemState) {
        throw 'CheckPair runs as the original limited user with both expected states.'
    }
    foreach ($expected in @(@($layout,$UserState),@($peer,$SystemState))) {
        $which = $expected[0]
        $release = $expected[1]
        $snapshot = Get-Snapshot $which
        if ($release -eq 'Removed') { Assert-NoRegistration $which }
        else { Assert-Installed $which $fixture.($release.ToLowerInvariant()) $snapshot }
        if ($which.Scope -eq 'user') {
            if ($release -eq 'Removed') { Wait-Removed -WithProbes }
            else {
                Assert-DataProbes
                $saved = Read-RunJson (Join-Path $work ($release.ToLowerInvariant()+'-state.json'))
                Assert-SameSnapshot $saved $snapshot 'other account maintenance, original user installation'
            }
        } else {
            $savedPath = Join-Path $work "peer-system-$release.json"
            if (Test-Path -LiteralPath $savedPath) { Assert-SameSnapshot (Read-RunJson $savedPath) $snapshot 'coexisting system installation' }
            else { Write-RunJson $savedPath $snapshot }
            if ($release -ne 'Removed') {
                $session = [IO.File]::Open((Join-Path $which.Root $lockName),'Open','Read','Read')
                $session.Dispose()
            }
        }
        Write-RunJson (Join-Path $run ($which.Scope+'.json')) $snapshot
    }
}

# A system run observes that administrator's HKCU. CheckPair brackets system maintenance from the actual user's HKCU.
$peerBefore = Get-Snapshot $peer
switch ($Phase) {
    'CleanCycle' { Test-CleanCycle }
    'InstallPrevious' {
        Assert-EmptyScope
        Invoke-LifecycleSetup 'install-previous' $previousDownload $fixture.previous @('--scope',$Scope)
        Save-PreviousInstallation
    }
    'CapturePrevious' { Save-PreviousInstallation }
    'Exercise' { Test-Upgrade }
    'Remove' { Test-Removal }
    'CheckPair' { Test-Pair }
}
Assert-SameSnapshot $peerBefore (Get-Snapshot $peer) "end of $Phase, opposite scope"
Write-RunJson (Join-Path $run 'passed.json') ([ordered]@{ phase=$Phase; scope=$Scope; sid=$sid
    previous=$fixture.previous.version; target=$fixture.target.version; session=(Get-Process -Id $PID).SessionId })
Write-Output "Passed $Scope $Phase. Evidence: $run"
