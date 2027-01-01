# GitHub distribution mirror

Push to the private GitLab project `cpjet64/riverswarm`, project ID 337. Its downstream is `https://github.com/cpjet64/RiverSwarm`. GitLab CI verifies the Rust CLI and release synchronization on Debian and macOS. Run the Windows gates in the README before each normal push. Windows hardware acceptance requires the native x64 WHP test.

## Setup

1. Disable pull requests in the GitHub mirror's General settings. Verify the repository API reports `has_pull_requests=false`.
2. Set a masked, protected GitLab CI variable named `RIVERSWARM_GITHUB_TOKEN`, scoped to environment `github-release-mirror`. A single GitHub fine-grained token with contents read/write for RiverSwarm only covers Git pushes and releases. Keep the recovery copy in the operator's encrypted credential store. The job uses its GitLab `CI_JOB_TOKEN` to fetch the canonical Git repository and read this project's tags, releases, release links, and linked package or job artifacts.
3. Protect the default branch and release tags. Apply protected release tags only to reviewed commits. Set up a recurring GitLab schedule against the protected default branch. Each scheduled run, protected default-branch push, and protected tag push reconciles all visible branches, tags and published release records. An ordinary feature branch is picked up by the next such run. A branch created and deleted between runs may never be visible. Keep it reachable until the mirror shows the expected tip.

### Git references

The job compares raw branch and tag object IDs, including unmerged feature branches and annotated tags. A matching public target needs no GitHub credential for this check. When refs differ, the job obtains full canonical histories in a temporary bare repository. It sends only new refs and fast-forward branch updates, then reads both hosts again. Downstream-only refs are preserved. Divergent branches and replaced tags keep their existing target objects. The job reports both SHA values, continues checking independent releases and finishes with a failure until the difference is resolved.

GitHub is downstream only. For shorter propagation delays or workflows with transient branches, configure an optional native GitLab HTTPS push mirror triggered by source pushes. Use `only_protected_branches=false`, `keep_divergent_refs=true`, and an empty branch filter. The scheduled protected CI job independently reconciles refs and releases with its single repository-scoped credential. A storage-exhaustion failure retains its ignored `.riverswarm-refs-*` scratch directory for diagnosis.

## Publish and verify

Create releases in GitLab. Use each release link's **name** as the exact filename users should download. Use immutable files in this project's generic package registry, project uploads, or job artifacts. An asset must fit GitHub's per-file limit and the runner must have room for its largest release file. External hosts, other projects, expiring query-string URLs, and redirects outside the allowed project file routes fail the job. GitLab's automatically generated source archives are separate from release links. GitHub generates source archives from the mirrored tag.

The job skips future-dated releases, checks GitHub's tag against GitLab's commit, streams and hashes each file, and compares the resulting GitHub asset name, size, and SHA-256. It stages a new release as a draft. After verifying the assets it publishes the GitLab title and Markdown notes. A SemVer tag with a prerelease suffix sets the GitHub prerelease flag. Published stable tags follow GitHub's legacy latest-release selection. The script never creates a release on GitLab.

Rerunning resumes a staging draft or updates notes and newly added assets on a published release. An unexpected file, changed digest, unrelated draft, or mismatched tag fails that release. Each release requires both the same raw tag object and the expected peeled commit. Other releases still reconcile and the job reports unresolved failures. Published releases are treated as durable records. Deleting a GitLab release or tag does not authorize deleting a published GitHub release. Verify the first real release by downloading its assets from both hosts and comparing hashes.

[GitLab push mirror settings](https://docs.gitlab.com/user/project/repository/mirror/push/) · [GitHub release assets](https://docs.github.com/en/rest/releases/assets)
