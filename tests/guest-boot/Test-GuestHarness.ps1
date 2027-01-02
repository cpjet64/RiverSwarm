#Requires -Version 5.1
# Parser and optional offline fixture tests only. This script never starts a VM.
[CmdletBinding(DefaultParameterSetName = 'Protocol')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Media')][string]$MediaDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Media')][string]$ScratchParent
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Fixture.ps1"
. "$PSScriptRoot\GuestRuntime.ps1"
Assert-WindowsX64

function Assert-Rejected([scriptblock]$Action, [string]$Reason) {
    try { & $Action }
    catch {
        if ($_.Exception.Message -notlike "$Reason*") { throw }
        return
    }
    throw "Expected rejection for $Reason."
}

function Test-ProofParser {
    $native = "RiverSwarm: accelerator=whpx`nRiverSwarm: shutdown=guest-shutdown`n"
    Assert-GuestPowerOff $native 'whpx'
    Assert-Rejected { Assert-GuestPowerOff $native 'tcg' } 'Expected the selected'
    Assert-Rejected { Assert-GuestPowerOff ($native.Replace('guest-shutdown', 'guest-reset')) 'whpx' } 'Expected the selected'
    Assert-Rejected { Assert-GuestPowerOff ($native + 'extra') 'whpx' } 'Expected the selected'
    $nonce = '2468ace13579'
    $first = 'b' * 64
    $second = 'c' * 64
    $id1 = '11111111-1111-4111-8111-111111111111'
    $id2 = '22222222-2222-4222-8222-222222222222'
    $id3 = '33333333-3333-4333-8333-333333333333'
    $line = "RS02 proof install $nonce $id1 $first -"
    $install = ConvertFrom-GuestProof $line install $nonce
    $mutate = ConvertFrom-GuestProof "RS02 proof mutate $nonce $id2 $first $second" mutate $nonce
    $verify = ConvertFrom-GuestProof "RS02 proof verify $nonce $id3 $first $second" verify $nonce
    Assert-GuestSequence @($install, $mutate, $verify)
    Assert-Rejected { ConvertFrom-GuestProof "$line junk" install $nonce } 'Malformed'
    Assert-Rejected { ConvertFrom-GuestProof "echo $line" install $nonce } 'Malformed'
    Assert-Rejected { ConvertFrom-GuestProof $line mutate $nonce } 'Stale'
    Assert-Rejected { ConvertFrom-GuestProof $line install '999999999999' } 'Stale'
    Assert-Rejected { Assert-GuestSequence @($install, $verify) } 'Unexpected phase'
    Assert-Rejected { Assert-GuestSequence @($install, $mutate, $verify, $verify) } 'Unexpected phase'
    $verify.second_sha256 = 'd' * 64
    Assert-Rejected { Assert-GuestSequence @($install, $mutate, $verify) } 'Second guest payload'
    $mutate.second_sha256 = $first
    Assert-Rejected { Assert-GuestSequence @($install, $mutate) } 'Second guest payload'
    $mutate.first_sha256 = 'e' * 64
    Assert-Rejected { Assert-GuestSequence @($install, $mutate) } 'First guest payload'
    Assert-Rejected {
        & "$PSScriptRoot\Test-GuestBoot.ps1" -RiverSwarm invalid -Qemu invalid -RunDirectory invalid `
            -MediaDirectory invalid -Accel software
    } 'This starts a real guest'
}

function Test-OfflineMedia {
    $base = Get-LocalItemPath $ScratchParent $true
    $dir = New-TestDirectory (Join-Path $base ('rs-media-' + [Guid]::NewGuid().ToString('N')))
    try {
        $fixture = New-GuestMedia $MediaDirectory $dir
        $stage = Join-Path $dir 'installer'
        $archive = Join-Path $stage 'installer.tar.gz'
        $files = @(Invoke-FixtureTar @('-tf', $archive))
        $expected = @('guest-install.sh', 'guest-proof.sh', 'sbin/extlinux',
            'usr/share/syslinux/mbr.bin', 'usr/share/syslinux/ldlinux.c32')
        if (Compare-Object $expected $files -CaseSensitive) { throw 'Unexpected installer overlay.' }
        if ($fixture.Args.Count -ne 8 -or $fixture.Args[6] -ne '--append' -or
            $fixture.Args[7] -notmatch 'apkovl=/installer.tar.gz') { throw 'Invalid installer command.' }
        $wrong = [pscustomobject]@{
            Name = 'tampered.tar.gz'
            Bytes = (Get-Item -LiteralPath $archive).Length
            Hash = '0' * 64
        }
        Assert-Rejected { Assert-FixtureFile $wrong $archive } 'Alpine fixture'
    } finally {
        Remove-GuestMedia $dir
        [IO.Directory]::Delete($dir)
    }
}

Test-ProofParser
if ($PSCmdlet.ParameterSetName -eq 'Media') { Test-OfflineMedia }
Write-Output "PASS guest test harness ($($PSCmdlet.ParameterSetName), PowerShell $($PSVersionTable.PSVersion)). No VM launched."
