# Exercise the release runner's downloaded WiX tool without a machine CLI or SDK.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or ![Environment]::Is64BitProcess) {
    throw 'This regression requires a native 64-bit Windows PowerShell host.'
}
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../..'))
. (Join-Path $repo 'ci/windows-tools.ps1')

$cache = Join-Path $repo '.ci-cache'
$scratch = Join-Path $cache ('wix-regression-' + [guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($scratch)
$oldPath = $env:PATH
$retain = $false
try {
    $env:PATH = [Environment]::SystemDirectory + ';' + $env:SystemRoot
    if (Get-Command dotnet -ErrorAction SilentlyContinue) { throw 'The test must run without a dotnet command.' }
    Use-PinnedWix $scratch {
        param($wix)
        $expected = 'E01D25690EF70779594650698E388EC0645C6025D3CB29FC50257E0AE7BA3F1F'
        if ((Get-FileHash -LiteralPath $wix).Hash -ne $expected) { throw 'Unexpected Framework x64 WiX executable.' }
        $fixture = Join-Path $scratch 'fixture'
        $version = '0.0.9'
        $commit = '0000000000000000000000000000000000000001'
        Invoke-ReleaseScript (Join-Path $PSScriptRoot 'New-Fixture.ps1') @{
            Directory=$fixture; WixPath=$wix; Version=$version; SourceCommit=$commit
        }
        $base = Join-Path $fixture "out/RiverSwarm-$version-windows-x64"
        Invoke-ReleaseScript (Join-Path $PSScriptRoot 'verify-pair.ps1') @{
            Version=$version; SourceCommit=$commit; Msi="$base.msi"; Zip="$base.zip"; WixPath=$wix
        }
    }
} catch {
    $retain = Test-ReleaseStorageFailure $_.Exception
    throw
} finally {
    $env:PATH = $oldPath
    if (!$retain -and [IO.Path]::GetDirectoryName($scratch) -eq $cache) {
        Remove-Item -LiteralPath $scratch -Recurse -Force
    }
}
