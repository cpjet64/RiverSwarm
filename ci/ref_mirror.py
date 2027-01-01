"""Publish canonical branches and tags to the RiverSwarm distribution mirror."""

import os
import re
import sys
from pathlib import Path

from git_transport import GitFailure, cancellation_signals, git, scratch_repository, storage_error


SOURCE = "https://gitlab.curtpme.com/cpjet64/riverswarm.git"
DESTINATION = "https://github.com/cpjet64/RiverSwarm.git"


class RefConflict(GitFailure):
    pass


def parse_refs(data):
    result = {}
    lines = data.removesuffix(b"\n").split(b"\n") if data else []
    for line in lines:
        oid_bytes, sep, ref_bytes = line.partition(b"\t")
        oid = oid_bytes.decode("ascii")
        ref = ref_bytes.decode("utf-8", errors="surrogateescape")
        if (not sep or not re.fullmatch("[a-f0-9]{40}", oid)
                or not ref.startswith(("refs/heads/", "refs/tags/"))
                or ".." in ref or "@{" in ref or re.search(r"[\x00-\x20\x7f~^:?*\[\\]", ref)
                or ref.endswith(".") or ref in result
                or any(not part or part.startswith(".") or part.endswith(".lock") for part in ref.split("/"))):
            raise GitFailure("Invalid Git reference in the advertised snapshot.")
        result[ref] = oid
    return result


class Refs:
    def __init__(self, root, source, dest, source_token, dest_token, *, local=False):
        self.root = root
        self.source, self.dest = source, dest
        self.source_token, self.dest_token = source_token, dest_token
        self.local = local

    def remote(self, args, *, source=False, write=False, check=True):
        url, user = (self.source, "gitlab-ci-token") if source else (self.dest, "x-access-token")
        token = self.source_token if source else self.dest_token if write else None
        return git(self.root, [args[0], *[url if a is None else a for a in args[1:]]],
                   endpoint=url, username=user, token=token, local=self.local, check=check)

    def advertised(self, *, source=False):
        _, data = self.remote(["ls-remote", "--refs", "--heads", "--tags", None], source=source)
        return parse_refs(data)

    def snapshot(self):
        # Use full histories from the canonical server. Runner checkouts may be shallow.
        self.remote(["fetch", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules", None,
                     "refs/heads/*:refs/heads/*", "refs/tags/*:refs/tags/*"], source=True)
        _, data = git(self.root, ["for-each-ref", "--format=%(objectname)%09%(refname)",
                                  "refs/heads/", "refs/tags/"], local=self.local)
        return parse_refs(data)

    def can_advance(self, ref, previous, new):
        if previous is None:
            return True
        if ref.startswith("refs/tags/"):
            return False
        status, _ = git(self.root, ["merge-base", "--is-ancestor", previous, new],
                        local=self.local, check=False)
        return status == 0

    def run(self):
        dest = self.advertised()
        source = self.advertised(source=True)
        if all(dest.get(ref) == oid for ref, oid in source.items()):
            return len(source)
        if not self.dest_token:
            raise GitFailure("Refs differ. RIVERSWARM_GITHUB_TOKEN is required to update GitHub.")
        fetched = self.snapshot()
        # Detect deletion, replacement, or appearance while objects were transferred.
        if fetched != self.advertised(source=True):
            raise GitFailure("Canonical refs changed during fetch. Retry with a fresh snapshot.")
        for ref, oid in fetched.items():
            if dest.get(ref) == oid or not self.can_advance(ref, dest.get(ref), oid):
                continue
            # A racing downstream writer can still reject the normal, unforced update.
            self.remote(["push", "--porcelain", "--no-verify", None, f"{oid}:{ref}"],
                        write=True, check=False)
        final = self.advertised()
        current = self.advertised(source=True)
        differences = [f"{ref} (GitLab {oid}, GitHub {final.get(ref, 'missing')})"
                       for ref, oid in current.items() if final.get(ref) != oid]
        if differences:
            raise RefConflict("Unresolved ref updates:\n" + "\n".join(differences))
        return len(current)


def reconcile_refs(workspace, source, dest, source_token, dest_token, *, local=False):
    with scratch_repository(workspace) as root:
        git(root, ["init", "--bare", "--template=", "--initial-branch=main", "."], local=local)
        return Refs(root, source, dest, source_token, dest_token, local=local).run()


def main():
    try:
        with cancellation_signals():
            count = reconcile_refs(Path.cwd(), SOURCE, DESTINATION, os.getenv("CI_JOB_TOKEN"),
                                   os.getenv("RIVERSWARM_GITHUB_TOKEN"))
    except RefConflict as exc:
        print(str(exc), file=sys.stderr)
        return 1
    except (GitFailure, UnicodeError) as exc:
        print(str(exc), file=sys.stderr)
        return 2
    except OSError as exc:
        print("Storage exhausted." if storage_error(exc) else "Ref-sync filesystem failure.",
              file=sys.stderr)
        return 2
    print(f"Verified {count} canonical branch/tag refs on GitHub.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
