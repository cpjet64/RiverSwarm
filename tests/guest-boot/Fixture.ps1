# Shared by the explicit downloader and the disconnected Windows test.
function Assert-WindowsX64 {
    if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or
        -not [Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        throw 'This test requires native x64 Windows PowerShell 5.1 or PowerShell 7 on Windows.'
    }
}

function Get-LocalItemPath([string]$Path, [bool]$Directory) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.FullName -notmatch '^[A-Z]:\\' -or $item.PSIsContainer -ne $Directory) {
        throw 'Expected a local file or directory of the specified type.'
    }
    $full = $item.FullName
    while ($null -ne $item) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Test files and working directories must avoid reparse points.'
        }
        if ($item -is [IO.DirectoryInfo]) { $item = $item.Parent } else { $item = $item.Directory }
    }
    return $full
}

function New-TestDirectory([string]$Path) {
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    $parent = Get-LocalItemPath ([IO.Path]::GetDirectoryName($full)) $true
    $name = [IO.Path]::GetFileName($full)
    if ($name -notmatch '^[a-zA-Z0-9._ -]+$' -or $name -match '[. ]$') {
        throw 'Specify a new, simple test folder name below an existing local directory.'
    }
    # Fail if it already exists. Never reuse another test or a real VM library.
    return (New-Item -ItemType Directory -Path (Join-Path $parent $name) -ErrorAction Stop).FullName
}

function Get-FixtureSources {
    $cdn = 'https://dl-cdn.alpinelinux.org/alpine/v3.22'
    [pscustomobject]@{
        Name = 'alpine-virt-3.22.8-x86_64.iso'
        Base = "$cdn/releases/x86_64"
        Bytes = 68157440
        Hash = '93ccf2243ee4fc19c78063774f92ff3d328390bae76bda5bfeaf42db46ce5059'
    }
    [pscustomobject]@{
        Name = 'syslinux-6.04_pre1-r16.apk'
        Base = "$cdn/main/x86_64"
        Bytes = 2101807
        Hash = 'e6e2f195b6312d4c394b97da921bb17b707cd30105da2d40f5bd2a7d726c718f'
    }
}

function Get-Sha256([string]$Path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($Path)
    try {
        return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '').ToLowerInvariant()
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}

function Assert-FixtureFile($Source, [string]$Path) {
    $file = Get-LocalItemPath $Path $false
    if ((Get-Item -LiteralPath $file).Length -ne $Source.Bytes -or
        (Get-Sha256 $file) -ne $Source.Hash) {
        throw "Alpine fixture size or SHA-256 mismatch for $($Source.Name)."
    }
}

function Invoke-FixtureTar([string[]]$Arguments) {
    & "$env:SystemRoot\System32\tar.exe" @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Windows tar failed with exit code $LASTEXITCODE." }
}

function New-GuestMedia([string]$MediaDirectory, [string]$RunDirectory) {
    $media = Get-LocalItemPath $MediaDirectory $true
    $sources = @(Get-FixtureSources)
    foreach ($source in $sources) {
        Assert-FixtureFile $source (Join-Path $media $source.Name)
    }
    $iso = Join-Path $media $sources[0].Name
    $apk = Join-Path $media $sources[1].Name
    $stage = New-TestDirectory (Join-Path $RunDirectory 'installer')
    $kernel = Join-Path $stage 'boot\vmlinuz-virt'
    $ram = Join-Path $stage 'boot\initramfs-virt'
    $archive = Join-Path $stage 'installer.tar.gz'
    $extra = Join-Path $stage 'setup.cpio'
    $loader = @('sbin/extlinux', 'usr/share/syslinux/mbr.bin', 'usr/share/syslinux/ldlinux.c32')
    Invoke-FixtureTar @('-xf', $iso, '-C', $stage, 'boot/vmlinuz-virt', 'boot/initramfs-virt')
    Invoke-FixtureTar (@('-xf', $apk, '-C', $stage) + $loader)
    if ((Get-Sha256 $kernel) -ne '8ce908a8cb28d55adcacacf8a16609fa400e07a8826f0084ae5b13b8cb91b9ab' -or
        (Get-Sha256 $ram) -ne 'e0e1b8ea4612f065cfc4c475c69e846d52039f2a08609d2205b882cb413c6ac2') {
        throw 'Unexpected Alpine kernel or initramfs.'
    }
    $scripts = @('guest-install.sh', 'guest-proof.sh')
    foreach ($scriptName in $scripts) {
        $scriptPath = Get-LocalItemPath (Join-Path $PSScriptRoot $scriptName) $false
        if ([IO.File]::ReadAllText($scriptPath).Contains("`r")) { throw 'Use LF for guest scripts.' }
    }
    # Alpine loads the named apkovl from a second, 4-byte-aligned newc archive.
    # No change is made to the ISO or the initramfs installed on the guest disk.
    $pack = @('--format=ustar', '-czf', $archive, '-C', $stage) + $loader + @('-C', $PSScriptRoot)
    Invoke-FixtureTar ($pack + $scripts)
    Invoke-FixtureTar @('--format=newc', '-cf', $extra, '-C', $stage, 'installer.tar.gz')
    $stream = [IO.File]::OpenWrite($ram)
    try {
        $stream.Position = $stream.Length
        while ($stream.Position % 4) { $stream.WriteByte(0) }
        $overlay = [IO.File]::ReadAllBytes($extra)
        $stream.Write($overlay, 0, $overlay.Length)
    } finally { $stream.Dispose() }
    $options = 'console=ttyS0,115200 quiet modules=virtio_blk,sr_mod,isofs,ext4 ' +
        'pkgs=sfdisk,e2fsprogs apkovl=/installer.tar.gz init=/bin/sh ' +
        'init_args=/guest-proof.sh riverswarm_install=1'
    return [pscustomobject]@{
        Args = @('--iso', $iso, '--kernel', $kernel, '--initrd', $ram, '--append', $options)
        IsoSha256 = $sources[0].Hash
        LoaderSha256 = $sources[1].Hash
        KernelSha256 = Get-Sha256 $kernel
        InstallerSha256 = Get-Sha256 $ram
    }
}

function Remove-GuestMedia([string]$RunDirectory) {
    $path = Join-Path $RunDirectory 'installer'
    if (-not (Test-Path -LiteralPath $path)) { return }
    $stage = Get-LocalItemPath $path $true
    # Only exact files produced by New-GuestMedia. Leave any unexpected files alone.
    $files = @('sbin/extlinux', 'usr/share/syslinux/mbr.bin', 'usr/share/syslinux/ldlinux.c32',
        'installer.tar.gz', 'setup.cpio', 'boot/vmlinuz-virt', 'boot/initramfs-virt')
    foreach ($name in $files) {
        $file = Join-Path $stage $name
        if (Test-Path -LiteralPath $file) { [IO.File]::Delete((Get-LocalItemPath $file $false)) }
    }
    foreach ($name in @('usr/share/syslinux', 'usr/share', 'usr', 'sbin', 'boot')) {
        $dir = Join-Path $stage $name
        if (Test-Path -LiteralPath $dir) { [IO.Directory]::Delete((Get-LocalItemPath $dir $true)) }
    }
    [IO.Directory]::Delete($stage)
}
