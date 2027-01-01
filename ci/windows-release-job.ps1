param([Parameter(Mandatory)][ValidateSet('promote','mirror')][string]$Action)
. (Join-Path $PSScriptRoot 'windows-tools.ps1')
$env:RIVERSWARM_VERIFIER_SHELL = (Get-Process -Id $PID).Path
if ($Action -eq 'promote') {
    Invoke-RiverPython ci/promote_windows.py
    exit $LASTEXITCODE
}
Invoke-RiverPython ci/ref_mirror.py
$refsStatus = $LASTEXITCODE
if ($refsStatus -gt 1) { exit $refsStatus }
Invoke-RiverPython ci/release_mirror.py
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
exit $refsStatus
