[CmdletBinding()]
param([Parameter(Mandatory)][string]$StagedGuard)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../Layout.ps1')
$assembly = [Reflection.Assembly]::Load([IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $StagedGuard).Path))
$type = $assembly.GetType('ReleaseGuard', $true)
$compare = $type.GetMethod('Compare', [Reflection.BindingFlags]'Static, NonPublic')
$precedence = '0.9.9','1.0.0-alpha','1.0.0-alpha.1','1.0.0-alpha.beta','1.0.0-beta',
    '1.0.0-beta.2','1.0.0-beta.11','1.0.0-beta.9999999999999999999','1.0.0-beta.10000000000000000000',
    '1.0.0-rc.1','1.0.0','1.1.0','255.255.65535'
foreach ($version in $precedence) {
    [void](Get-MsiVersion $version)
    $a = $precedence.IndexOf($version)
    foreach ($other in $precedence) {
        $expectation = [Math]::Sign($a - $precedence.IndexOf($other))
        if ([Math]::Sign($compare.Invoke($null, @($version,$other))) -ne $expectation) {
            throw "Incorrect precedence for $version and $other"
        }
    }
}
if ($compare.Invoke($null, @('1.2.3+build.1','1.2.3+build.2')) -ne 0) { throw 'Metadata changed precedence.' }
foreach ($invalid in '1.0','0.01.0','1.0.0-01','1.0.0-rc.01','1.0.0+','256.0.0','0.256.0','0.0.65536') {
    $rejected = $false
    try { [void](Get-MsiVersion $invalid) } catch { $rejected = $true }
    if (!$rejected) { throw "Invalid MSI release version accepted: $invalid" }
}
Write-Output 'Passed 169 SemVer precedence comparisons, metadata equivalence and eight invalid/bounded MSI versions.'
