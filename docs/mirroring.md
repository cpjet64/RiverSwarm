# GitHub distribution mirror

Push to the private GitLab project `cpjet64/riverswarm`, project ID 337. Its downstream is `https://github.com/cpjet64/RiverSwarm`. GitLab CI checks the shared Rust core and CLI on Windows x64, Debian and macOS. Windows also runs its desktop, installer, updater and offline guest harness tests. Run the [native Windows checks](../README.md#validation) before pushing. The [real guest procedure](../tests/guest-boot/README.md) is a separate opt-in test. A green source pipeline alone establishes neither hardware acceleration nor guest persistence.

## Setup

1. Disable pull requests in the GitHub mirror's General settings. Verify the repository API reports `has_pull_requests=false`. Keep merge requests disabled on the private source.
2. Set `RIVERSWARM_GITHUB_TOKEN` as a protected, masked and hidden GitLab variable. Use the environment scope `github-release-mirror` and turn value expansion off. A fine-grained GitHub token limited to RiverSwarm with Contents read/write covers Git pushes and releases. Keep its recovery copy in the operator's encrypted credential store. GitLab's job token reads the private source, release records and artifacts.
3. Protect the default branch and limit creation of `v*` tags to Maintainers. Apply a release tag only to the verified release candidate. An hourly schedule runs against protected `main`. Each scheduled run, protected default-branch push, and protected tag push reconciles all visible branches, tags and published release records. An ordinary feature branch is picked up by the next such run. A branch created and deleted between runs may never be visible. Keep it reachable until the mirror shows the expected tip.

## Publish a Windows candidate

Prepare the exact versioned release from a validated `main` commit. The `windows-protected`, `debian-protected` and `macos-protected` jobs must all report that same parent commit in `verified-source.sha`. The candidate commit updates the Cargo version, lockfile version and dated `CHANGELOG.md` section. Use the subject `Prepare Windows release v<VERSION>`. Push that commit to private GitLab. The protected Windows job builds the release files, signs them and records their digests. Exercise those candidate bytes before creating the release tag.

When publication is approved, create the protected annotated version tag on the accepted candidate commit. Use the annotation `Windows candidate job: <job ID>` to identify the exact verified job. The pipeline retrieves the signed files from that job and copies the tagged changelog entry into the release notes. GitHub publishes the v0.1.0 Windows development preview as a prerelease, outside the stable update channel.

| Windows x64 download | Catalog covering the exact download bytes |
| --- | --- |
| `RiverSwarm-<version>-windows-x64-setup.exe` | `RiverSwarm-<version>-windows-x64-setup.exe.cat` |
| `RiverSwarm-<version>-windows-x64.zip` | `RiverSwarm-<version>-windows-x64.zip.cat` |

### Git references

The job compares raw branch and tag object IDs, including unmerged feature branches and annotated tags. A matching public target needs no GitHub credential for this check. When refs differ, the job obtains full canonical histories in a temporary bare repository. It sends only new refs and fast-forward branch updates, then reads both hosts again. Downstream-only refs are preserved. Divergent branches and replaced tags keep their existing target objects. The job reports both SHA values, continues checking independent releases and finishes with a failure until the difference is resolved.

GitHub is downstream only. For shorter propagation delays or workflows with transient branches, configure an optional native GitLab HTTPS push mirror triggered by source pushes. Use `only_protected_branches=false`, `keep_divergent_refs=true`, and an empty branch filter. The scheduled protected CI job independently reconciles refs and releases with its single repository-scoped credential. A storage-exhaustion failure retains its ignored `.riverswarm-refs-*` scratch directory for diagnosis.

## Verify a mirrored release

The protected Windows job verifies the candidate record, signing catalogs, package contents, published tag and tagged changelog before it uploads software to GitHub. The four software assets must point to the same immutable candidate job in this project. GitHub generates its own source archives from the mirrored tag.

The mirror skips future-dated releases and compares the GitHub asset name, size and SHA-256 with the verified source. It stages a new release as a draft, then publishes the GitLab title and Markdown notes after all assets pass. SemVer prereleases and the designated first development preview are marked as prereleases on GitHub.

Rerunning resumes a staging draft or updates notes and newly added assets on a published release. An unexpected file, changed digest, unrelated draft, or mismatched tag fails that release. Each release requires both the same raw tag object and the expected peeled commit. Other releases still reconcile and the job reports unresolved failures. Published releases are treated as durable records. Deleting a GitLab release or tag does not authorize deleting a published GitHub release. Verify the first real release by downloading its assets from both hosts and comparing hashes.

[GitLab push mirror settings](https://docs.gitlab.com/user/project/repository/mirror/push/) · [GitHub release assets](https://docs.github.com/en/rest/releases/assets)
