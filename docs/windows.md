# Windows development preview

Use RiverSwarm v0.1.0 in a disposable Windows x64 test environment only. Do not use it with live VMs, production workloads or valuable VM data. This release provides a desktop, an installed and a portable distribution, an updater and a command-line hypervisor diagnostic. Guest OS installation, snapshots and production VM management are under development.

## Install or extract

Find the preview and its changelog under [GitHub Releases](https://github.com/cpjet64/RiverSwarm/releases). For either installed option, open `RiverSwarm-0.1.0-windows-x64-setup.exe` normally. Choose who should have access and select **Install**.

| Choice | Location and access | How to start |
| --- | --- | --- |
| **Just for me** (default) | `%LOCALAPPDATA%\Programs\RiverSwarm` in your Windows profile. No administrator approval is needed. | Select **RiverSwarm** on the Start menu. |
| **All users** | `%ProgramFiles%\RiverSwarm`. Approve the Windows administrator prompt for installation and maintenance. | Select **RiverSwarm (All Users)** on the Start menu. |
| **Portable ZIP** | Extract the entire `RiverSwarm-0.1.0-windows-x64.zip` to its own writable local folder. No registration is needed. | Open `riverswarm-desktop.exe` in that folder. Keep the updater, inventory and catalog with it. |

Both installed copies can coexist and receive updates independently. Keep portable folders outside the two install locations. For this preview, use local Windows folders without junctions or symbolic links. Allow space for the current files, staged replacements and one backup during maintenance.

To run the diagnostic, use `riverswarm.exe probe` from the package directory on a Windows x64 host with Windows Hypervisor Platform enabled. Setup does not enable Windows features, install a driver or restart the computer.

The desktop title bar shows the application name followed by its version. The CLI reports the same version with `riverswarm.exe --version`. The setup EXE and both editions include their runtime and require no separate Visual C++ Redistributable installation.

## Verify a download

The publisher is **Curt P. Software**, with a certificate issued by Curt's private CA. Windows may display **Unknown publisher** on machines that do not trust that CA. Verify the source before approving elevation. Setup and the updater verify the pinned publisher in-process and do not change Windows trust stores. Each download has a matching signed catalog covering its complete bytes.

To check a downloaded package with the release verifier, place its matching catalog beside it. On a Windows machine with the private CA trust and the Windows SDK signing tools, run this example from the RiverSwarm source checkout.

```powershell
.\ci\signing\verify-file.ps1 -Path .\RiverSwarm-0.1.0-windows-x64-setup.exe
.\ci\signing\verify-file.ps1 -Path .\RiverSwarm-0.1.0-windows-x64-setup.exe.cat -Member .\RiverSwarm-0.1.0-windows-x64-setup.exe
.\ci\signing\verify-file.ps1 -Path .\RiverSwarm-0.1.0-windows-x64.zip.cat -Member .\RiverSwarm-0.1.0-windows-x64.zip
```

## VM management in 0.2.0 development builds

The [VM guide](virtual-machines.md) covers the source preview. Both installation scopes and portable copies use the current user's VM library, separate from the application directory. Keep the whole library when changing editions. Shut down guests and exit the desktop and CLI before servicing any copy. Rolling back to the signed v0.1.0 preview leaves the library on disk, but that version cannot open it.

## Update settings

While open, the desktop checks public GitHub Releases for stable updates. When a newer version is available, it shows the release notes and offers **Update** or **Defer**. The default interval is one day. Choose 1–43,200 minutes or clear **Check automatically** and save. **Check now** works even when automatic checks are off.

The updater preserves the current installation choice. A system update requires administrator approval. A portable update replaces only the packaged files in the current directory. v0.1.0 is a GitHub prerelease for manual evaluation. Stable update checks skip previews.

## Repair, recovery and removal

The copies share the current user's preferences at `%LOCALAPPDATA%\RiverSwarm\updates.json`. Close the desktop before backing up or restoring that file. Keep a separate backup of any user data.

- Close all sessions of the copy being serviced, including other Windows users for a shared installation. Open **Settings → Apps → Installed apps** and choose the entry labeled **Current User** or **All Users**. Use **Modify** to repair or **Uninstall** to remove that copy. Setup retains a signed repair copy locally. Cached removal uses the Windows PowerShell component to retire the executable after Windows releases it.
- If setup is interrupted, close RiverSwarm and reopen the signed setup with the same scope. Keep the recovery directory intact. A failed replacement restores the previous files, Start menu entry and registration. An unexpected file change stops automatic recovery so you can inspect it safely.
- To revert to a lower version, first remove the newer copy and then install the earlier signed release. To remove a portable copy, delete only its five distribution files. Preserve local resources, including `cuda` and `d3dlayers`, and keep VM data and settings.
