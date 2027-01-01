# RiverSwarm packages for Windows x64

Choose `RiverSwarm-<version>-windows-x64-setup.exe` for an installation. Setup starts at the invoking user's privilege level and offers **Just for me** and **All users**. Portable users can extract `RiverSwarm-<version>-windows-x64.zip` into a dedicated folder and open `riverswarm-desktop.exe`.

## Release build

Run the protected Windows candidate job on the reviewed commit. The build uses native Rust MSVC, 64-bit PowerShell, Python 3, Windows SDK signing tools and the protected signer.

1. Build the four release binaries with `cargo build --locked --release --bins --features windows-desktop`. Run `stage.ps1 -Version <version> -BinaryDirectory <release-dir> -Destination <new-stage>`.
2. Sign the CLI, desktop and updater. Copy the identical signed bytes into both payload trees. Each flavor contains `riverswarm.exe`, `riverswarm-desktop.exe`, `updater/riverswarm-update.exe`, `riverswarm-package.json` and `riverswarm-package.cat`.
3. Run `manifest.ps1 -Version <version> -PayloadDirectory <tree> -Kind <installed|portable> -SourceCommit <sha>` on each tree. Generate a signed catalog over each manifest using `ci/signing/sign-catalog.ps1`.
4. Run `package.ps1 -Version <version> -Stage <stage> -OutputDirectory <output>`. It verifies the signed payloads and embeds the installed ZIP in the Rust setup stub as neutral resource `RT_RCDATA/101`. Neutral resource `RT_MANIFEST/1` requests `asInvoker` and Common Controls v6. The portable ZIP has its own signed inventory and the same three executables.
5. Sign the completed setup EXE. Create detached catalogs for the exact finished EXE and ZIP. The catalog filenames append `.cat` to each download name. The setup catalog binds `<setup.exe>.sha256.bin`, a record containing the complete signed EXE's SHA-256 as exactly 64 lowercase ASCII characters. The ZIP catalog binds the raw ZIP as `<portable.zip>.bin`.
6. Run `tests/verify-pair.ps1 -Version <version> -SourceCommit <sha> -Setup <setup.exe> -Zip <portable.zip>`. It verifies the outer signatures and catalog memberships, reads the setup resources without executing code, validates both inventories and all six packaged PE signatures, and compares the executable bytes across flavors. Release promotion and mirroring also verify signed candidate provenance.

## Offline packaging tests

Run `tests/test-packaging.ps1` in 64-bit Windows PowerShell. The test compiles an inert x64 Rust stub, generates test catalogs locally, and checks resource extraction, package integrity and release-gate rejection. It uses temporary files under the repository's ignored `.ci-cache` directory. Fixture packages have a distinct `Fixture-RiverSwarm-` filename prefix.
