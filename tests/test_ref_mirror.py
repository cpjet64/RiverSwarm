import base64
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))

from git_transport import GitFailure, git, git_environment
from ref_mirror import DESTINATION, SOURCE, RefConflict, Refs, parse_refs, reconcile_refs


class GitMirrorTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="ref-test-", dir=Path.cwd())
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.source, self.target, self.work = [self.root / name for name in ("origin", "public", "work")]
        for repo in (self.source, self.target, self.work):
            repo.mkdir()
            bare = [] if repo == self.work else ["--bare"]
            git(repo, ["init", *bare, "--template=", "--initial-branch=main", "."], local=True)
        self.cmd("config", "user.name", "Test fixture")
        self.cmd("config", "user.email", "fixture@example.invalid")
        self.commit("first")
        self.cmd("push", self.source.as_uri(), "HEAD:refs/heads/main")

    def cmd(self, *args):
        return git(self.work, list(args), local=True)[1].decode().strip()

    def commit(self, value):
        (self.work / "marker.txt").write_text(value, encoding="utf-8")
        self.cmd("add", "--", "marker.txt")
        self.cmd("commit", "-m", value)
        return self.cmd("rev-parse", "HEAD")

    def reconcile(self, token="test-only"):
        return reconcile_refs(self.root, self.source.as_uri(), self.target.as_uri(),
                              "test-job", token, local=True)

    def refs(self, repo):
        return parse_refs(git(self.work, ["ls-remote", "--refs", "--heads", "--tags", repo.as_uri()],
                              local=True)[1])

    def test_unmerged_branch_tags_history_fast_forward_and_tokenless_retry(self):
        first = self.cmd("rev-parse", "HEAD")
        self.cmd("switch", "-c", "feature/touch")
        self.commit("feature only")
        self.cmd("tag", "-a", "v1", "-m", "annotated release")
        self.cmd("tag", "light")
        self.cmd("push", self.source.as_uri(), "HEAD", "refs/tags/v1", "refs/tags/light")
        self.assertEqual(self.reconcile(), 4)
        self.assertEqual(self.refs(self.target), self.refs(self.source))
        self.assertNotEqual(self.refs(self.target)["refs/tags/v1"], self.refs(self.target)["refs/tags/light"])
        self.assertEqual(git(self.target, ["cat-file", "-t", first], local=True)[1], b"commit\n")
        self.cmd("switch", "main")
        second = self.commit("ordinary advance")
        self.cmd("push", self.source.as_uri(), "HEAD")
        self.assertEqual(self.reconcile(), 4)
        self.assertEqual(self.refs(self.target)["refs/heads/main"], second)
        with patch.object(Refs, "snapshot", side_effect=AssertionError("unnecessary fetch")):
            self.assertEqual(self.reconcile(token=None), 4)
        self.assertEqual(list(self.root.glob(".riverswarm-refs-*")), [])

    def test_missing_token_with_ahead_source_leaves_target_empty(self):
        with self.assertRaisesRegex(GitFailure, "RIVERSWARM_GITHUB_TOKEN"):
            self.reconcile(token=None)
        self.assertEqual(self.refs(self.target), {})

    def test_remote_only_refs_divergent_branch_and_annotation_are_preserved(self):
        self.reconcile()
        self.cmd("tag", "-a", "v1", "-m", "mirror annotation")
        self.cmd("push", self.target.as_uri(), "refs/tags/v1", "HEAD:refs/heads/public-only")
        self.cmd("tag", "-f", "-a", "v1", "-m", "different canonical annotation")
        self.cmd("push", self.source.as_uri(), "refs/tags/v1")
        self.cmd("switch", "-c", "other")
        self.commit("public only")
        self.cmd("push", self.target.as_uri(), "HEAD:refs/heads/main")
        established = self.refs(self.target)
        self.cmd("switch", "main")
        new = self.commit("new canonical branch point")
        self.cmd("push", self.source.as_uri(), "HEAD", "HEAD:refs/heads/independent")
        with self.assertRaises(RefConflict) as failure:
            self.reconcile()
        current = self.refs(self.target)
        self.assertEqual({k: current[k] for k in established}, established)
        self.assertEqual(current["refs/heads/independent"], new)
        self.assertIn("refs/tags/v1", str(failure.exception))
        self.assertIn("refs/heads/main", str(failure.exception))
        self.assertIn(established["refs/heads/main"], str(failure.exception))

    def test_source_moves_during_fetch_defers_writes(self):
        original = Refs.snapshot

        def advance(mirror):
            snapshot = original(mirror)
            self.commit("raced source update")
            self.cmd("push", self.source.as_uri(), "HEAD")
            return snapshot

        with patch.object(Refs, "snapshot", advance):
            with self.assertRaisesRegex(GitFailure, "changed during fetch"):
                self.reconcile()
        self.assertEqual(self.refs(self.target), {})
        self.assertEqual(self.reconcile(), 1)


class SubprocessBoundaryTests(unittest.TestCase):
    def test_git_uses_lf_records_even_for_unicode_separators_in_ref_names(self):
        oid = "f" * 40
        ref = "refs/heads/line\u2028break"
        self.assertEqual(parse_refs(f"{oid}\t{ref}\n".encode()), {ref: oid})

    def test_one_url_scoped_header_no_inherited_credentials_or_tracing(self):
        raw = "synthetic-test-value"
        injected = {"GIT_TRACE": "1", "GIT_CONFIG_PARAMETERS": "malicious",
                    "GIT_ASKPASS": "malicious", "RIVERSWARM_GITHUB_TOKEN": raw,
                    "CI_JOB_TOKEN": "unrelated", "GIT_SSL_NO_VERIFY": "1"}
        with patch.dict(os.environ, injected):
            env = git_environment(Path.cwd(), endpoint=DESTINATION, username="x-access-token", token=raw)
        self.assertTrue(injected.keys().isdisjoint(env))
        self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "https")
        settings = {env[f"GIT_CONFIG_KEY_{i}"]: env[f"GIT_CONFIG_VALUE_{i}"]
                    for i in range(int(env["GIT_CONFIG_COUNT"]))}
        key = f"http.{DESTINATION}.extraHeader"
        encoded = base64.b64encode(("x-access-token:" + raw).encode()).decode()
        self.assertEqual(settings[key], "Authorization: Basic " + encoded)
        self.assertNotIn(f"http.{SOURCE}.extraHeader", settings)
        self.assertEqual(settings["http.followRedirects"], "false")
        self.assertEqual(settings["credential.helper"], "")
        self.assertEqual(env["GIT_CONFIG_GLOBAL"], os.devnull)
