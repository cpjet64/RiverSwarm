# RiverSwarm

RiverSwarm is an independent Rust VM manager starting on Windows. Its first executable milestone exercises a private Windows x64 virtual CPU. Full operating-system installation, the desktop manager, and the remaining host backends are under development.

## Run the Windows probe

On x64 Windows with Windows Hypervisor Platform enabled, run the following from this directory with a native Rust MSVC toolchain.

```powershell
cargo run --locked --release -- probe
```

The probe creates its own partition with one virtual CPU and a single 4 KiB guest page. It executes a fixed guest program, checks for a halt and reads back the arithmetic result. A successful run prints `WHP x64: private virtual CPU halted with AX=0x4353.` The parent gives the worker ten seconds to finish. Each run owns its partition and exits after releasing it. The probe has no persistent configuration, VM disks, network, installer or service. Diagnostics go to the console.

## Validation

```powershell
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
py -3 -B -m unittest discover -s tests -p "test_*.py"
cargo build --locked --release
cargo test --locked --test commands private_vcpu_runs_arithmetic_and_halts -- --ignored --exact
```

The last command exercises the real Windows hypervisor. Its result is required for Windows x64 execution evidence. Machines without WHP can run the CLI contract tests. No operating-system guest has passed acceptance yet.

## Product scope

Windows, macOS and Linux are each requested as both host and guest families. Record the host OS, hardware, host and guest CPU architectures, guest build, accelerator, and tested features for every combination. Emulated and accelerated runs require separate results. The first full-OS milestone is a clean install into a disposable disk, writing a marker, shutting down, restarting the host application and reading the marker after reboot.

| Physical host | Windows guest | Linux guest | macOS guest |
| --- | --- | --- | --- |
| Windows, first host | Planned | Planned | Requested, execution and licensing unresolved |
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
