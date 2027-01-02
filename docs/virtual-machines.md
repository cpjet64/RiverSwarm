# Virtual machines in 0.2.0-dev.1

**Unreleased source preview. Use disposable guests and test data only.** The published v0.1.0 packages cannot manage VMs. This guide covers a single local host. It needs no background service, network account or guest agent.

## Before you start

Use a trusted local installation of `qemu-system-x86_64` with its PC firmware. RiverSwarm supplies neither QEMU nor guest images. Use installation media you trust and are allowed to run. Guests see a BIOS PC with one virtio block disk (`/dev/vda` on Linux), standard VGA and **no network adapter**. Choose an x86-64 installer that can finish offline and supports BIOS boot and virtio storage.

| Host | Default engine location | Native acceleration on x86-64 |
| --- | --- | --- |
| Windows x64 | `C:\Program Files\qemu\qemu-system-x86_64.exe` | Windows Hypervisor Platform (WHPX) |
| macOS | `/opt/homebrew/bin/qemu-system-x86_64` or `/usr/local/bin/qemu-system-x86_64` | Hypervisor.framework (HVF) |
| Linux | `/usr/bin/qemu-system-x86_64` or `/usr/local/bin/qemu-system-x86_64` | KVM |

To use another location, set `RIVERSWARM_QEMU` to the executable's absolute path in the process starting RiverSwarm. Native mode fails if its accelerator is unavailable. Choose **Software emulation** (`--accel software`) for TCG, including on ARM hosts with an x86-64 emulator. The host matrix describes the implemented choices. Real guest coverage is tracked [separately](../README.md#product-scope).

Use a private local disk with room for the full configured size of every sparse image. Leave RAM, CPU and storage headroom for the host and emulator. Supported inputs are 1–64 vCPUs, 128–262144 MiB RAM and 64–1048576 MiB disk. These limits do not measure host capacity.

## Windows desktop

Build from the repository root with native Rust MSVC on x64 Windows.

```powershell
cargo build --locked --release --bins --features windows-desktop
.\target\release\riverswarm-desktop.exe
```

1. Select **New VM** and give the machine a unique name. The form starts at 2 vCPUs, 2048 MiB RAM and 16384 MiB disk. Choose the acceleration mode and select **Create VM**. The new disk is blank.
2. Select **Start from ISO** and choose a local ISO. A graphical QEMU build is required. Install to the new guest disk. Media selection applies to this boot only.
3. Power off from inside the guest and wait for **Stopped**. Keep the manager open until the guest exits. A guest reset ends this session, so use **Start from disk** for the next boot or the next installation stage.
4. Reopen RiverSwarm. Select the same machine and **Start from disk**. Check the files you saved in the guest.

Use **Refresh** after another client changes the library. **Shut down** sends an ACPI power-button request. The guest must handle it. **Force stop** can lose data or corrupt the filesystem and needs explicit confirmation. **Remove** identifies the VM, defaults to cancellation and permanently removes the selected disk on confirmation.

## Shared command line

Use `cargo build --locked --release` for the CLI on any supported host. Run `target/release/riverswarm vm --help` for the current command list. These PowerShell examples use a fresh disposable VM and assume you already have suitable installation media.

```powershell
$river = (Resolve-Path .\target\release\riverswarm.exe).Path
$machine = & $river vm create "Alpine lab" --cpus 2 --memory-mib 768 --disk-mib 1024 --accel native | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or !$machine.id) { throw 'VM creation failed' }
& $river vm show $machine.id
& $river vm run $machine.id --window --iso 'C:\Images\installer.iso'
```

After poweroff, start from disk. The same ID works after closing the shell or restarting the host. Use `vm list` to look it up.

```powershell
& $river vm list
& $river vm run $machine.id --window
```

- Creation defaults to 2 vCPUs, 1024 MiB RAM, 8192 MiB disk and native acceleration. Creation, list, show, stop and delete return JSON. Keep the 32-character ID even when a name contains spaces.
- `vm run` keeps its owner in the foreground. `--window` selects GTK on Windows and Linux and Cocoa on macOS. Without it, the guest serial console uses stdin and stdout. Configure the guest for `ttyS0` or it may appear silent. Diagnostics go to stderr. Keep both outputs draining. A slow reader may lose console output.
- For direct kernel boot, supply `--kernel FILE` and optionally `--initrd FILE` and `--append TEXT`. Omit all media arguments for a disk-only boot.
- In a second shell using the same library, run `riverswarm vm stop ID` and check `riverswarm vm show ID` until the state is `stopped`. A stop accepted before the guest CPUs are released cancels the launch. Once the guest starts, an ordinary stop requests ACPI shutdown. An unanswered request leaves the guest running. Only `riverswarm vm stop ID --force` requests an immediate power cut.
- To remove an inactive, disposable test disk permanently, repeat its exact ID in `riverswarm vm delete ID --confirm ID`. Duplicate starts and deletion of an active disk are refused.

## Data and recovery

`RIVERSWARM_HOME` overrides the library directory. Use an absolute private path with no redirected folders, junctions or symlinks. Give both clients the same setting. The default locations are as follows.

| Host | VM library |
| --- | --- |
| Windows | `%LOCALAPPDATA%\RiverSwarm\VMs` |
| macOS | `$HOME/Library/Application Support/RiverSwarm/VMs` |
| Linux | `$XDG_DATA_HOME/RiverSwarm/VMs` or `$HOME/.local/share/RiverSwarm/VMs` |

The directory contains `library.sqlite3`, `machines/<id>/disk.raw` and `machines/<id>/owner`. The owner record binds the native file identities of both the disk and the lock file. Do not edit the database or replace either file with a copy. On Windows a long directory name may exceed the local serial socket limit. Run the CLI from the library directory or use a shorter private path for a new library.

**Back up offline.** Shut down every guest, confirm the state and close all clients. Record the output of `vm show` for each machine, its program version and its library location. Copy the entire inactive library to private backup storage and verify file lengths and SHA-256 digests. Allow for sparse files to expand. Preserve the original files.

**Restore into a separate test library.** Keep the backup read-only. Create a fresh VM with the recorded CPU, memory, acceleration and exact disk size. With both VMs stopped and all clients closed, use a byte stream to copy the backed-up raw image into the existing, newly created disk from offset zero. Open the destination in place and flush it to disk. A file replacement would change its identity. Check that the destination length and SHA-256 match the backup before booting. Only use this procedure with an empty destination you just created. The restored machine has a new ID.

**Upgrade and rollback.** Back up first, keep the VM library separate from program files and close every session before switching versions. Retain a matching application build for the backed-up library. Downgrading to 0.1.0 cannot provide VM access. The project refuses unknown library versions and does not automatically migrate earlier unpublished test schemas.

**If something fails.** Inspect `vm show ID` for `state` and `last_error`, or read the desktop VM status. After an abnormal manager exit, check the guest filesystem before continuing. If the library becomes inaccessible, restore access and retry **Refresh**. Use the guest's own shutdown if the host controls are unavailable. A removal interrupted after confirmation may report `Removal incomplete`. Check the ID before confirming removal again. Keep unexpected files and ownership errors for diagnosis.

For reproducible evidence, use the [offline Linux boot test](../tests/guest-boot/README.md). It verifies a real installed system, new kernel boot IDs and two files created inside the guest. Its test init process is specific to this fixture. Interactive GUI installation, snapshots, networking, guest integration and production disaster recovery remain unqualified.
