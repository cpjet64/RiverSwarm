# RiverSwarm for Windows x64

The MSI installs for the current user in `%LOCALAPPDATA%\Programs\RiverSwarm` and creates a Start menu shortcut. It requires native x64 Windows 10 version 1709 or later with Windows Installer and .NET Framework 4.x. Use the full product's documented Windows requirements for VM support.

Close RiverSwarm before opening a newer MSI. Windows Installer can also repair or uninstall the product through Settings. It tracks the CLI, desktop, updater, and two release inventory files. User settings and saved VM data outside the application directory survive upgrades and removal. Extra files inside the directory also stay in place. A fresh install refuses to overwrite an existing portable copy. The MSI maintenance guard rejects redirected application paths and active desktop sessions. A pending maintenance marker after an interrupted installation is volatile and clears on Windows restart.

Windows 11 version 24H2 build 26100.1742 introduced credential prompts for MSI repairs. On that build, a silent repair under a standard account can stop before RiverSwarm’s maintenance guard runs. Later Windows updates refined this behavior. [Microsoft’s repair guidance](https://support.microsoft.com/help/5067315)

Portable users extract the ZIP into a dedicated writable directory and run `riverswarm-desktop.exe`. The inventory identifies each flavor. Installed and portable releases contain the same three signed executables. The signed inventory binds those bytes to the exact release version and source commit.

## Building a release

Use 64-bit PowerShell on Windows, WiX Toolset 5.0.2, and the release binaries produced by the repository build. Each step uses a new staging or output directory.

1. Run `stage.ps1 -Version <semver> -BinaryDirectory <directory> -Destination <stage>`. The binary input directory contains `riverswarm-desktop.exe`, `riverswarm.exe`, and `riverswarm-update.exe`. The stage includes both payload trees and a private `tools/ReleaseGuard.exe` for the MSI.
2. Sign the three executables and copy the same signed bytes into the corresponding paths of both payload trees. Sign the MSI guard.
3. In each flavor, run `manifest.ps1 -Version <semver> -PayloadDirectory <stage>/<kind> -Kind <kind> -SourceCommit <sha>` for `installed` and `portable`. Create the signed `riverswarm-package.cat` in each tree covering that tree's exact `riverswarm-package.json`.
4. Run `package.ps1 -Version <semver> -Stage <stage> -OutputDirectory <output> -WixPath <wix>`. Release packaging verifies the staged PE signatures and both inventory catalogs. The output names preserve the exact SemVer with prerelease identifiers and build metadata.
5. Sign the MSI, create a detached catalog for each finished distribution, then run `tests/verify-pair.ps1 -Version <semver> -SourceCommit <sha> -Msi <msi> -Zip <zip> -WixPath <wix> -SigningVerifier <ci/signing/verify-file.ps1> -MsiCatalog <msi.cat> -ZipCatalog <zip.cat>`. This extracts the MSI and ZIP into separate directories, verifies both manifest memberships and file hashes, and compares the embedded executable bytes. It also verifies the MSI guard.

The largest MSI numeric core is `255.255.65535`. Tags without a representable core, invalid SemVer, or more than 100 characters are rejected. Prerelease upgrades follow SemVer ordering, including numeric prerelease identifiers of arbitrary magnitude within the length limit. Releases with the same precedence and different build metadata cannot replace each other through MSI install. To restore an earlier release, use Settings to uninstall the newer one first, then install the earlier signed MSI. Back up user settings and VM data before reverting across releases with application-data changes.

## Validation

- `tests/New-Fixture.ps1 -Directory <new-dir> -Version 0.0.9 -WixPath <wix>` creates unsigned synthetic packages, without launching or registering them. Its two launchable application names and the updater contain Windows fixture executables.
- `tests/test-guard.ps1 -StagedGuard <stage>/tools/ReleaseGuard.exe` checks MSI version limits and SemVer ordering without accessing the registry.
- Inside a disposable Windows guest only, run `tests/test-lifecycle.ps1 -PreviousMsi <fixture> -TargetMsi <signed-release> -WorkDirectory <new-dir> -DisposableMachine` in a fresh, non-elevated 64-bit user profile. It requires inbox Windows PowerShell 5.1 or later. It exercises actual MSI installation, active-session refusal, late rollback after removing the old product, upgrade, downgrade refusal, repair, and uninstall. It repairs the registered product with `msiexec /fomus {ProductCode}`, checks the failed guard action in each busy-operation log, and requires repair to restore a missing CLI byte for byte. The guest logs and preserved data probes remain available for inspection.
