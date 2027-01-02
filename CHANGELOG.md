# RiverSwarm changelog

## [0.2.0-dev.1] - 2027-01-02

Unreleased development build for disposable test environments only. Do not use it with live VMs, production workloads or valuable VM data.

- Start the shared VM core for Windows, macOS and Linux. Each VM has a persistent identity, CPU, memory and disk limits, and an explicit choice of native acceleration or software emulation.

## [0.1.0] - 2027-01-01

Windows development preview — for disposable test environments only. Do not use this release with live VMs, production workloads, or valuable VM data.

This preview lets you try the Windows desktop, installer, updater and hypervisor diagnostic. It cannot install or manage a full guest OS yet. Download the preview manually from GitHub Releases. Automatic checks skip prereleases.

- On Windows x64, open the setup EXE and choose **Just for me** (default, no administrator rights) or **All users** (administrator approval required). Both copies can coexist. For a portable copy, extract the ZIP in its own writable folder and open `riverswarm-desktop.exe`.
- The installer and both editions run without a separate Visual C++ Redistributable installation.
- The title bar displays **RiverSwarm 0.1.0**. The CLI includes a Windows Hypervisor Platform diagnostic that runs a private virtual CPU.
- The desktop checks public GitHub Releases for stable updates. Review the release notes before choosing **Update** or **Defer**. Set the interval, disable automatic checks completely or use **Check now**. Updates preserve the installation type and scope.
- Repair and uninstall each installed copy independently from Windows **Installed apps**. Setup keeps settings, local GPU resources and saved VM data. If a replacement fails, setup can restore the previous files, registration and Start menu shortcut.
- Curt P. Software signs the setup EXE, desktop, CLI and updater with a private CA. Each download has a matching `.cat` file. Windows may display an unknown publisher on machines that do not trust that CA.
