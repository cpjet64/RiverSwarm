# GitHub distribution mirror

Push to the private GitLab project `cpjet64/riverswarm`, project ID 337. Its downstream is `https://github.com/cpjet64/RiverSwarm`. GitLab CI verifies the Rust CLI and release synchronization on Debian and macOS. Run the Windows gates in the README before each normal push. Windows hardware acceptance requires the native x64 WHP test.

## Setup

1. Configure a GitLab repository **push mirror** to the GitHub HTTPS Git endpoint. Use a GitHub fine-grained token with contents read/write for RiverSwarm only. Keep its recovery copy in the operator's encrypted credential store. Supply credentials through the host's credential settings or approved secret client. Keep divergent refs and mirror all branches and tags (`keep_divergent_refs=true`, `only_protected_branches=false`). Leave branch filters empty.
2. Disable pull requests in the GitHub mirror's General settings. Verify the repository API reports `has_pull_requests=false`.
3. Set a masked, protected GitLab CI variable named `RIVERSWARM_GITHUB_TOKEN`, scoped to environment `github-release-mirror`, with GitHub contents read/write for this repository. The job uses its own GitLab `CI_JOB_TOKEN` to read the canonical release and private package files. Ensure this job can read this project's releases, release links and the package or job artifacts used as release assets.
4. Protect the default branch and release tags. Configure a recurring GitLab pipeline schedule against the protected default branch. GitLab release records can be created or edited after a tag is pushed. The schedule checks all published records and retries missed work. Protected default-branch pushes and protected tag pushes also reconcile. The tag job can run before a new GitLab release exists.

## Publish and verify

Create releases in GitLab. Use each release link's **name** as the exact filename users should download. Use immutable files in this project's generic package registry, project uploads, or job artifacts. An asset must fit GitHub's per-file limit and the runner must have room for its largest release file. External hosts, other projects, expiring query-string URLs, and redirects outside the allowed project file routes fail the job. GitLab's automatically generated source archives are separate from release links. GitHub generates source archives from the mirrored tag.

The job skips future-dated releases, checks GitHub's tag against GitLab's commit, streams and hashes each file, and compares the resulting GitHub asset name, size, and SHA-256. It stages a new release as a draft. After verifying the assets it publishes the GitLab title and Markdown notes. A SemVer tag with a prerelease suffix sets the GitHub prerelease flag. Published stable tags follow GitHub's legacy latest-release selection. The script never creates a release on GitLab.

Rerunning resumes a staging draft or updates notes and newly added assets on a published release. An unexpected file, changed digest, unrelated draft, or mismatched tag fails that release. Other releases still reconcile and the job reports unresolved failures. Published releases are treated as durable records. Deleting a GitLab release or tag does not authorize deleting a published GitHub release. Verify the first real release by downloading its assets from both hosts and comparing hashes. For an annotated tag, check raw tag-object identity between GitLab and GitHub as part of native Git mirror verification.

[GitLab push mirror settings](https://docs.gitlab.com/user/project/repository/mirror/push/) · [GitHub release assets](https://docs.github.com/en/rest/releases/assets)
