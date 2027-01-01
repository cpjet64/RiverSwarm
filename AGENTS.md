# RiverSwarm development

RiverSwarm is an independent Rust project. Work on Windows first. Keep the Windows desktop, installers, update helpers and their tests scoped to Windows. Preserve the command-line interface on every host.

## Delivery

Push reviewed changes to the canonical private GitLab repository. GitLab CI mirrors branches, tags and releases to the public `cpjet64/RiverSwarm` GitHub repository. Keep pull requests and merge requests disabled. The application reads its updates from public GitHub Releases.

Run the native Windows gates before pushing. Keep signing and publication on protected refs. Use the Cargo package version as the source of the SemVer displayed by the CLI and desktop. A release tag is `v` followed by that version. Put user-visible changes in `CHANGELOG.md` and use the matching entry for the GitLab and GitHub release notes.

Build the installer and portable release from the same reviewed commit. Sign release candidates with the project's private code-signing CA and verify the shipped files before publishing. Promote the exact verified bytes. Keep private signing material in the established signing service. A finished build or green pipeline alone does not authorize a public software release.

Installation and updates must preserve the user's VM data, local resources and settings. Exercise normal install, upgrade, rollback and uninstall against a disposable Windows target. Leave existing guests and the workstation's trust stores alone during testing.
