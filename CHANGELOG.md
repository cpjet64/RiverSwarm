# RiverSwarm changelog

## [0.1.0] - 2027-01-01

Windows development preview — for disposable test environments only. Do not use this release with live VMs, production workloads, or valuable VM data.

Publication is on hold. In a standard Windows 11 user account, a failed MSI upgrade restored the old program files but left Windows Installer reporting the replacement version as installed. This candidate has no public installer or portable download.

- On Windows x64, run the per-user MSI to add RiverSwarm to the Start menu, or extract the portable ZIP and open `riverswarm-desktop.exe`. Both show `RiverSwarm 0.1.0` in the title bar.
- The installer, desktop, CLI and native updater are signed by Curt P. Software using a private CA. Download the matching `.msi.cat` or `.zip.cat` alongside the package to verify its bytes.
- Both editions check public GitHub Releases for stable updates. Read the release notes before choosing Update or Defer, set the check interval, or disable automatic checks and use Check now. Download this preview manually from the releases page.
- Opening RiverSwarm during an update or installer maintenance exits quietly so setup can finish replacing the application. Other startup errors still display an explanation.
- Added a Windows Hypervisor Platform diagnostic that runs a private virtual CPU. Full guest provisioning and management remain in development.
