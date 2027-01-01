# Windows development preview

Use RiverSwarm v0.1.0 in a disposable Windows x64 test environment only. Do not use it with live VMs, production workloads or valuable VM data. This release provides a desktop, an installed and a portable distribution, an updater and a command-line hypervisor diagnostic. Guest OS installation, snapshots and production VM management are under development.

## Install or extract

The v0.1.0 software packages are awaiting installer qualification. The public mirror currently carries only a release-mirroring test.

Once published, the Windows development preview and its changelog will appear in [public releases](https://github.com/cpjet64/RiverSwarm/releases).

- For an installed copy, run `RiverSwarm-0.1.0-windows-x64.msi` and open RiverSwarm from the Start menu. The installer is per-user.
- For a portable copy, extract the complete `RiverSwarm-0.1.0-windows-x64.zip` to a dedicated writable folder. Open `riverswarm-desktop.exe` there. Keep the update helpers, manifest and catalog together.
- For the diagnostic, run `riverswarm.exe probe` from the package directory on a Windows x64 host with Windows Hypervisor Platform enabled.

The desktop title bar shows the application name followed by its version. The CLI reports the same version with `riverswarm.exe --version`.

## Verify a download

The publisher is **Curt P. Software**, with a certificate issued by Curt's private CA. Windows trust prompts depend on the local machine's trust policy. The release includes a signed `.cat` catalog for the exact bytes of each downloadable package.

To check a downloaded package with the release verifier, place its matching catalog beside it. On a Windows machine with the private CA trust and the Windows SDK signing tools, run this example from the RiverSwarm source checkout.

```powershell
.\ci\signing\verify-file.ps1 -Path .\RiverSwarm-0.1.0-windows-x64.zip.cat -Member .\RiverSwarm-0.1.0-windows-x64.zip
```

## Update settings

The desktop checks the public GitHub repository for stable releases. When a newer version is available, it shows the release notes and offers **Update** or **Defer**. Choose the check interval in the desktop settings or turn automatic checks off. **Check now** is available for a manual check. Both distributions use the same release feed and select the package for their installation type.

v0.1.0 is designated a GitHub prerelease. When it is available, download it manually from the releases page for evaluation. Stable update checks skip previews.

The desktop stores the current user's check settings in `%LOCALAPPDATA%\RiverSwarm\updates.json`. Close the desktop before making or restoring a backup of that file. To remove the installed copy, use Windows **Installed apps**. Keep any separately stored user data and VM files when removing a portable copy.
