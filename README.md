# RiverSwarm

RiverSwarm is an independent Rust VM manager in development. **Use disposable test environments only. Do not use live VMs, production workloads or valuable data.**

**Building from source** gives you RiverSwarm `0.2.0-dev.1`. Create a VM, install an x86-64 operating system from local media, shut it down and boot from its private disk. The [VM guide](docs/virtual-machines.md) covers the Windows desktop, the shared Windows, macOS and Linux CLI, QEMU prerequisites and recovery. The only real guest qualification so far is the [offline Alpine test on Windows x64](tests/guest-boot/README.md).

**Downloading [v0.1.0](https://github.com/cpjet64/RiverSwarm/releases/tag/v0.1.0)** gives you the earlier Windows x64 preview with the desktop, updater and hypervisor diagnostic. VM management is still unreleased. Choose **Just for me** or **All users** in setup, or extract the **portable ZIP** in a writable folder. See the [Windows guide](docs/windows.md) and [changelog](CHANGELOG.md).

## Run the Windows probe

On x64 Windows with Windows Hypervisor Platform enabled, run the following from this directory with a native Rust MSVC toolchain.

```powershell
cargo run --locked --release -- probe
```

The probe creates its own partition with one virtual CPU and a single 4 KiB guest page. It executes a fixed guest program, checks for a halt and reads back the arithmetic result. A successful run prints `WHP x64: private virtual CPU halted with AX=0x4353.` The parent gives the worker ten seconds to finish. Each run owns its partition and exits after releasing it. The probe has no persistent configuration, VM disks, network, installer or service. Diagnostics go to the console.

## Validation

The regular Windows x64 verification uses a hidden test desktop, disposable files and a simulated QEMU peer. It checks the VM library and lifecycle, CLI, desktop, setup choices, packaging, updater and offline boot-test parser. It does not launch a VM, change Windows features or sign anything.

```powershell
.\ci\verify-windows-source.ps1
```

For the shared core and CLI on macOS and Linux, run the following from a native Rust checkout.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
./target/release/riverswarm --version
```

On Windows x64 the following optional tests access the local hypervisor and public GitHub feed respectively. Coordinate before using host virtualization.

```powershell
cargo test --locked --test commands private_vcpu_runs_arithmetic_and_halts -- --ignored --exact
cargo test --locked --features windows-desktop --bin riverswarm-update reads_live_anonymous_release_metadata_and_validates_the_github_asset_redirect -- --ignored
```

Follow the [real guest test](tests/guest-boot/README.md) separately to install Alpine, write two guest-generated files and verify them across fresh processes and disk-only boots. It can also check an additional cold boot after a disposable Windows host restarts. The [packaging guide](packaging/windows/README.md) covers isolated Windows installation tests.

## Product scope

Windows, macOS and Linux are each requested as both host and guest families. Record the host OS, hardware, host and guest CPU architectures, guest build, accelerator, and tested features for every combination. Emulated and accelerated runs require separate results. The first full-OS milestone is a clean install into a disposable disk, writing a marker, shutting down, restarting the host application and reading the marker after reboot.

| Physical host | Windows guest | Linux guest | macOS guest |
| --- | --- | --- | --- |
| Windows x64 | Planned | Alpine 3.22.8 x86-64, offline installation and persistence with WHPX | Requested, execution and licensing unresolved |
| macOS | Planned | Planned | Planned on eligible Apple hardware |
| Linux | Planned | Planned | Requested, execution and licensing unresolved |

Apple's ordinary virtualization grant for qualifying uses specifies Apple-branded computers already running macOS. Each macOS guest release needs a review of the terms applicable to that release and evidence from the actual execution host. Remote management of a Mac is a separate capability. [Apple license agreements](https://www.apple.com/legal/sla/)

| Parity area | Observable behavior to prove |
| --- | --- |
| Provisioning and lifecycle | Install from local and downloaded images, apply guest tools, allocate CPU/RAM/GPU, persist IDs, stop gracefully or force a stop, grow disks and recover after reopening the manager. Cover Windows, macOS and distinct Linux provisioning flows including Ubuntu and Omarchy. |
| Snapshots and templates | Restore a snapshot, boot independent clones, and create a reusable template from an installed guest. Confirm isolation with distinct disk markers. |
| Networking | Verify isolation, NAT, selectable adapters, private and external networks, and management connections on each supported backend. |
| Display and input | Test multiple guests and monitors, layouts, fullscreen, resolution, HDR, screenshots, relative and absolute input, thumb buttons, keyboard, Unicode, secure attention and gamepads with feedback. Closing a viewer must leave its guest running. |
| Sharing and peripherals | Verify two-way clipboard and file transfer, name conflicts and cancel, speaker playback, real mic samples and revocation, exclusive USB assignment, and storage safe eject. |
| GPU and media | Exercise each supported graphics API, hardware video, compute and acceleration path with an actual workload. Publish results by adapter, host, backend and guest. |
| Automation | Trace the reference's 54 declared API operations and streaming behaviors to independent black-box cases for the local authenticated API, CLI, SDK and MCP. Include progress, event streaming and user takeover. |
| Packaging and updates | Ship installed and portable Windows editions. Both read matching public GitHub Releases, display notes and offer Update or Defer. Test custom check intervals and zero automatic network requests when disabled. Preserve local GPU resources and VM state through updates and rollback. Display the version alongside the app name in the title bar. |

## Delivery requirements

Private GitLab is canonical. GitLab CI/CD runs builds and verification. Mirror pushed branches and tags to public GitHub with their original commit IDs, including ordinary feature branches. Mirror each published GitLab release's tag, title, notes and exact binaries. Verify asset digests and allow retry after partial publication. Clients fetch the matching release for their platform and installation type from that public repository.

Development and CI run on [RiverSwarm on GitLab](https://gitlab.curtpme.com/cpjet64/riverswarm). The [GitHub mirror](https://github.com/cpjet64/RiverSwarm) distributes commits and published assets. The GitHub repository disables pull requests. See the [mirror setup and verification](docs/mirroring.md) for the release job, credentials, and recovery procedure.
