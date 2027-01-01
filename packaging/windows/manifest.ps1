[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$PayloadDirectory,
    [Parameter(Mandatory)][ValidateSet('installed','portable')][string]$Kind,
    [Parameter(Mandatory)][ValidatePattern('\A[0-9a-f]{40}\z')][string]$SourceCommit
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'Layout.ps1')
[void](Get-MsiVersion $Version)
$root = (Assert-PlainPath $PayloadDirectory).FullName
# A detached catalog must never be reused after editing its member.
if (Test-Path -LiteralPath (Join-Path $root $catalogName)) { throw 'Use a fresh staging tree before signing.' }
$existing = @(Get-PayloadPaths $root | Where-Object { $_ -cne $manifestName })
Assert-FileSet $existing $payloadPaths
$entries = foreach ($name in $payloadPaths) {
    [ordered]@{ path=$name; sha256=(Get-FileHash -LiteralPath (Join-Path $root $name) -Algorithm SHA256).Hash.ToLowerInvariant() }
}
$manifest = [ordered]@{ format=1; product='RiverSwarm'; version=$Version; arch='x64'; kind=$Kind.ToLowerInvariant()
    project_id=337; source_commit=$SourceCommit.ToLowerInvariant(); files=@($entries) }
[IO.File]::WriteAllText((Join-Path $root $manifestName), ($manifest | ConvertTo-Json -Depth 4), $utf8)
