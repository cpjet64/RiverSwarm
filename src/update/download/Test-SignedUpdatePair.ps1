<#
.SYNOPSIS
    Verify signed RiverSwarm 0.1.0-rc.1 and 0.1.0 Windows release candidates offline.
.DESCRIPTION
    Each directory must contain its canonical setup executable, portable ZIP and
    both signed catalog companions. The test uses repository-local scratch for
    a portable update. It does not run the installer or change Windows trust.
.EXAMPLE
    .\src\update\download\Test-SignedUpdatePair.ps1 -PreviousDirectory .\rc1 -CurrentDirectory .\candidate
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PreviousDirectory,
    [Parameter(Mandatory)][string]$CurrentDirectory
)
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or -not [Environment]::Is64BitProcess) {
    throw 'Run signed-pair qualification on Windows x64.'
}

function Get-CandidateDirectory([string]$Path, [string]$Version) {
    $candidate = Get-Item -LiteralPath $Path -ErrorAction Stop
    if ($candidate -isnot [IO.DirectoryInfo]) { throw "Expected a candidate directory for $Version." }
    foreach ($ending in @('-setup.exe','-setup.exe.cat','.zip','.zip.cat')) {
        $asset = Join-Path $candidate.FullName "RiverSwarm-$Version-windows-x64$ending"
        if (-not [IO.File]::Exists($asset)) { throw "Missing signed candidate input $asset" }
    }
    return $candidate.FullName
}

$old = Get-CandidateDirectory $PreviousDirectory '0.1.0-rc.1'
$new = Get-CandidateDirectory $CurrentDirectory '0.1.0'
if ($old -eq $new) { throw 'Expected distinct predecessor and release directories.' }
$manifest = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\..\Cargo.toml')).Path
$test = 'update::download::tests::signed_pair::candidate_pair_requires_verified_bytes_and_preserves_portable_state'
$previousSetting = $env:RIVERSWARM_PAIR_PREVIOUS
$currentSetting = $env:RIVERSWARM_PAIR_CURRENT
try {
    $env:RIVERSWARM_PAIR_PREVIOUS = $old
    $env:RIVERSWARM_PAIR_CURRENT = $new
    $receipt = $null
    $digest = '[0-9a-f]{64}'
    $pattern = "RIVERSWARM_SIGNED_PAIR_OK old=0\.1\.0-rc\.1 new=0\.1\.0 old_setup=$digest old_zip=$digest new_setup=$digest new_zip=$digest$"
    & cargo test --manifest-path $manifest --locked --offline --features windows-desktop --bin riverswarm-update -- --exact $test --nocapture |
        ForEach-Object {
            Write-Host $_
            if ($_ -cmatch $pattern) { $receipt = $Matches[0] }
        }
    if ($LASTEXITCODE -ne 0) { throw "Signed-pair qualification failed with Cargo exit $LASTEXITCODE." }
    if (-not $receipt) { throw 'The real two-candidate transaction produced no qualification receipt.' }
    Write-Output $receipt
} finally {
    [Environment]::SetEnvironmentVariable('RIVERSWARM_PAIR_PREVIOUS', $previousSetting, 'Process')
    [Environment]::SetEnvironmentVariable('RIVERSWARM_PAIR_CURRENT', $currentSetting, 'Process')
}
