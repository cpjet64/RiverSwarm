# RiverSwarm packages for Windows x64

Choose `RiverSwarm-<version>-windows-x64-setup.exe` for an installation. Setup starts at the invoking user's privilege level and offers **Just for me** and **All users**. Portable users can extract `RiverSwarm-<version>-windows-x64.zip` into a dedicated folder and open `riverswarm-desktop.exe`.

## Release build

Run the protected Windows candidate job on the reviewed commit. The build uses native Rust MSVC, the Visual Studio x64 C++ Build Tools with `vswhere` and `dumpbin`, 64-bit PowerShell, Python 3, Windows SDK signing tools and the protected signer.

Build from the repository root so Cargo loads the x64 Windows MSVC configuration. Setup, the desktop, the CLI and the updater link the C runtime statically. Staging and final package verification inspect the executable imports and reject dependencies on a separately installed Visual C++ Redistributable.

1. Build the four release binaries with `cargo build --locked --release --bins --features windows-desktop`. Run `stage.ps1 -Version <version> -BinaryDirectory <release-dir> -Destination <new-stage>`.
2. Sign the CLI, desktop and updater. Copy the identical signed bytes into both payload trees. Each flavor contains `riverswarm.exe`, `riverswarm-desktop.exe`, `updater/riverswarm-update.exe`, `riverswarm-package.json` and `riverswarm-package.cat`.
3. Run `manifest.ps1 -Version <version> -PayloadDirectory <tree> -Kind <installed|portable> -SourceCommit <sha>` on each tree. Generate a signed catalog over each manifest using `ci/signing/sign-catalog.ps1`.
4. Run `package.ps1 -Version <version> -Stage <stage> -OutputDirectory <output>`. It verifies the signed payloads and embeds the installed ZIP in the Rust setup stub as neutral resource `RT_RCDATA/101`. Neutral resource `RT_MANIFEST/1` requests `asInvoker` and Common Controls v6. The portable ZIP has its own signed inventory and the same three executables.
5. Sign the completed setup EXE. Create detached catalogs for the exact finished EXE and ZIP. The catalog filenames append `.cat` to each download name. The setup catalog binds `<setup.exe>.sha256.bin`, a record containing the complete signed EXE's SHA-256 as exactly 64 lowercase ASCII characters. The ZIP catalog binds the raw ZIP as `<portable.zip>.bin`.
6. Run `tests/verify-pair.ps1 -Version <version> -SourceCommit <sha> -Setup <setup.exe> -Zip <portable.zip>`. It verifies the outer signatures and catalog memberships, reads the setup resources without executing code, validates both inventories and all six packaged PE signatures, and compares the executable bytes across flavors. Release promotion and mirroring also verify signed candidate provenance.

## Offline packaging tests

Run `tests/test-packaging.ps1` in 64-bit Windows PowerShell. The test compiles an inert x64 Rust stub, generates test catalogs locally, and checks resource extraction, package integrity and release-gate rejection. It uses temporary files under the repository's ignored `.ci-cache` directory. Fixture packages have a distinct `Fixture-RiverSwarm-` filename prefix.

## Maintenance and acceptance

Run Setup without arguments for the scope selector. For unattended installation use `--scope user --quiet` or `--scope system --quiet`. Windows still requests administrator approval for system changes. Use `--repair` or `--uninstall` with the same scope and version. The updater supplies both `--update-from` and `--expected-version` and checks the signed installation again afterward. Setup refuses arbitrary destination paths and downgrades.

The session lock allows multiple readers. Setup takes exclusive access before it prepares the backup and signed replacement. A flushed intent file records fixed-slot hashes and the before and after versions. Recovery works only inside the chosen installation, its matching Start menu location and its own registration. Keep the existing setup recovery folder if a replacement fails. Reopen the signed setup and choose the same scope.

Run the following checks before tagging a release.

1. Use `tests/windows-delivery/release.py --artifacts <directory> --version <version> --receipt <new-json>` from the project root for each protected candidate. This verifies signed downloads, inventories, installed and portable desktop behavior and setup cancellation. Keep the receipts with the private evidence.
2. For the first preview, use `src/update/download/Test-SignedUpdatePair.ps1 -PreviousDirectory <rc-dir> -CurrentDirectory <preview-dir>` on the actual signed 0.1.0-rc.1 and 0.1.0 downloads. Require the four digest values and successful portable update, failure and recovery checks.
3. Use a fresh disposable Windows 11 VM for installation tests. Copy both signed setups and matching receipts to read-only inputs. In each interactive profile, run `tests/New-Fixture.ps1` from the packaging directory with `-Scope`, `-PreviousSetup`, `-PreviousReceipt`, `-TargetSetup`, `-TargetReceipt`, a fresh `-WorkDirectory` and `-DisposableMachine`. Use one standard user and a separate administrator.
4. Run `tests/test-lifecycle.ps1` with the same scope, work directory and disposable switch. Exercise `-Phase CleanCycle`. Install the previous download from the GUI in a normal session, observing the approval prompt for **All users**. Run `CapturePrevious`, `Exercise` and `Remove` as separate phases. System maintenance checks require the elevated administrator token. The standard user's `CheckPair` phase takes `-UserState` and `-SystemState` values of `Previous`, `Target` or `Removed`. Check coexistence before and after each scope changes. Preserve each phase receipt and verify no unrelated files, settings or data changed.
