# RiverSwarm changelog

## [0.1.0-rc.1] - 2027-01-01

Windows development preview — for disposable test environments only. Do not use this release with live VMs, production workloads, or valuable VM data.

This private candidate supplies the earlier signed installation for the upgrade and recovery tests. It has no public release. Full guest operating system installation, snapshots and production VM management remain in development.

- On Windows x64, open the setup EXE and choose **Just for me** (default, no administrator rights) or **All users** (administrator approval required). Both copies can coexist. For a portable copy, extract the ZIP in its own writable folder and open `riverswarm-desktop.exe`.
- The installer and both editions run without a separate Visual C++ Redistributable installation.
- The title bar displays **RiverSwarm 0.1.0-rc.1**. The CLI includes a Windows Hypervisor Platform diagnostic that runs a private virtual CPU.
- The desktop checks public GitHub Releases for stable updates. Review the release notes before choosing **Update** or **Defer**. Set the interval, disable automatic checks completely or use **Check now**. Updates preserve the installation type and scope.
- Repair and uninstall each installed copy independently from Windows **Installed apps**. Setup keeps settings, local GPU resources and saved VM data. If a replacement fails, setup can restore the previous files, registration and Start menu shortcut.
- Curt P. Software signs the setup EXE, desktop, CLI and updater with a private CA. Each download has a matching `.cat` file. Windows may display an unknown publisher on machines that do not trust that CA.
