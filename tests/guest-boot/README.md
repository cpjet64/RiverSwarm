# Real Linux guest acceptance on Windows x64

Run this opt-in test in an approved disposable Windows 11 VM. Coordinate a window with
the operator **before** launching a guest on a workstation. Neither the downloader
nor the harness checks start a VM. No test changes Windows features or reboots Windows.

Use 64-bit Windows PowerShell 5.1 or PowerShell 7, the Windows version of `tar.exe`,
a built RiverSwarm CLI, and a trusted x86-64 QEMU installation with its firmware.
Allow two virtual CPUs, 768 MiB guest RAM, a new 1 GiB disk and room for installation
files. The paths below assume an existing ignored `.ci-cache` folder. Choose a fresh
run directory each time. The scripts refuse to reuse a library for a new installation.

## Prepare on a connected machine

```powershell
.\tests\guest-boot\Get-GuestMedia.ps1 -Directory .ci-cache\alpine-boot
.\tests\guest-boot\Test-GuestHarness.ps1 -MediaDirectory .ci-cache\alpine-boot -ScratchParent .ci-cache
```

The downloader retrieves only the [official Alpine virt 3.22.8 x86_64 ISO](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/x86_64/alpine-virt-3.22.8-x86_64.iso)
and [Alpine's Syslinux package](https://dl-cdn.alpinelinux.org/alpine/v3.22/main/x86_64/syslinux-6.04_pre1-r16.apk).
The ISO omits the disk bootloader. `Fixture.ps1` pins sizes and SHA-256 digests,
including the [published ISO checksum](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/x86_64/alpine-virt-3.22.8-x86_64.iso.sha256).
Keep downloaded files out of Git and release artifacts. Copy these two files, this
test directory with LF shell scripts, and the two programs with their dependencies to
the disconnected test machine. No Python, Linux tools on Windows, or network is required
during the guest test. The harness checks hash rejection and the serial proof parser.
Run it without arguments for protocol checks only.

## Run in the approved window

```powershell
$test = @{
    RiverSwarm = '.\target\debug\riverswarm.exe'
    Qemu = 'C:\Program Files\qemu\qemu-system-x86_64.exe'
    RunDirectory = '.ci-cache\guest-run-01'
    Accel = 'software'
    ConfirmDisposable = $true
}
.\tests\guest-boot\Test-GuestBoot.ps1 @test -MediaDirectory .ci-cache\alpine-boot
```

Choose `native` to require Windows Hypervisor Platform (WHPX). `software` requires
TCG. A missing or mismatched accelerator report fails the test. Only child processes
get the test library and QEMU settings. Each boot runs a fresh `vm run` command.
Use the optional `-DiagnosticLog` switch to keep a filtered progress log for this pinned guest in the private run directory. Do not publish these local logs.
Allow up to 300 seconds to install and 160 seconds per disk boot, plus up to 30
seconds for each poweroff. Use process exit status and `evidence.json` together.

1. The guest checks the blank target, partitions `/dev/vda`, installs Alpine userspace
   from the verified ISO onto ext4 and installs Syslinux with the stock kernel and
   initramfs. It generates 4 KiB from Linux random data, syncs, unmounts and powers off.
2. Host preparation files are removed. A disk-only boot runs the installed BusyBox
   init, verifies a writable ext4 root on `vda1`, reads the first file, writes a second
   independently generated file, syncs, remounts read-only and powers off.
3. Another disk-only boot reads both files. A fresh serial challenge, distinct Linux
   boot IDs and matching SHA-256 digests are required. The host sends no expected file
   contents or digests. Successful runs delete the test VM and verify the library is
   empty. Every boot requires the selected accelerator and a QMP `guest-shutdown` event. A reset, abnormal exit or extra diagnostic fails the test. The JSON records program and media hashes, boot evidence and status `passed`.
   It excludes raw console output and payload bytes.

The test guest has a dedicated boot probe in `/etc/inittab` and no network. This proves
cold boots of this Linux test system and data persistence. It does not establish
interactive desktop, other guest OS, or crash recovery support.

### Optional verification after a Windows host reboot

On a **disposable Windows host** with reboot permission, add `-KeepForHostRestart`
to the initial command. Check `passed-kept` in `evidence.json`. After the authorized
host reboot, recreate the same `$test` values and run the following.

```powershell
.\tests\guest-boot\Test-GuestBoot.ps1 @test -ResumeAfterHostRestart
```

This verifies a later Windows boot time, checks the same binaries and library, and
requires a fourth Linux boot and both original file hashes. Success removes the VM
and writes `evidence-after-host-restart.json`. On failure, inspect the reported stage
and preserve the isolated run directory for diagnosis. Check `vm show` with
`RIVERSWARM_HOME` set to that run's `library` before removing any failed VM.

### Optional live controls on a second, blank disk

Run this within the same approved test window. Use a **new directory**. The test
waits for the Alpine installer prompt and withholds the partitioning challenge.
It rejects a second start and a deletion while active, confirms that an
unanswered ACPI request leaves the guest alive, then explicitly forces a stop.
It also interrupts its own manager, verifies that its QEMU process exits, checks
the failed state and removes the test machine. The result is `controls.json`.

```powershell
$controls = $test.Clone()
$controls.RunDirectory = '.ci-cache\guest-controls-01'
.\tests\guest-boot\Test-GuestControls.ps1 @controls -MediaDirectory .ci-cache\alpine-boot
```

### Check captured evidence offline

Use a Windows development machine with Python 3.11 or newer. Supply the SHA-256
digests of the exact CLI and engine binaries you staged. With a Windows restart
and the separate controls test, use the following.

```powershell
$boot = $test.RunDirectory
$cliHash = (Get-FileHash -LiteralPath $test.RiverSwarm -Algorithm SHA256).Hash
$qemuHash = (Get-FileHash -LiteralPath $test.Qemu -Algorithm SHA256).Hash
py -3 -B tests/windows-delivery/guest_evidence.py "$boot\evidence-after-host-restart.json" `
    --accel $test.Accel --cli-sha256 $cliHash --qemu-sha256 $qemuHash `
    --before-restart "$boot\evidence.json" --controls "$($controls.RunDirectory)\controls.json"
```

For a normal three-boot test, give `evidence.json` as the first argument and omit
`--before-restart`. Omit `--controls` if that separate test did not run. The
checker validates IDs, hashes, boot order, media, shutdown, timestamps and removal
across the captures. It needs a trusted test record. It cannot authenticate the
origin of an arbitrary JSON file or replace the real guest run.
