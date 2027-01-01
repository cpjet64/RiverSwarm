import copy
import hashlib
import io
import sys
import unittest
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))

from release_http import Client, GITHUB, PROJECT, MirrorError, allowed_asset
from release_mirror import reconcile as reconcile_all


@contextmanager
def already_verified(client, _src, _sources, _raw):
    # These tests isolate the GitHub transfer protocol. Release policy has separate tests.
    yield lambda _name, url: client.asset(url)


def reconcile(client, now):
    return reconcile_all(client, now, gate=already_verified)


SHA = "a" * 40
TAG_OBJ = "b" * 40
NOW = datetime(2027, 1, 1, tzinfo=timezone.utc)
CONTENTS = b"build\x00\xff"
FILE = PROJECT + "/packages/generic/riverswarm/v1/RiverSwarm.zip"


class Services:
    def __init__(self):
        self.src = {
            "tag_name": "v1.0.0-rc.1", "name": "Candidate one",
            "description": "Fix the viewer.\n\n* DPI scaling",
            "commit": {"id": SHA}, "released_at": "2026-12-01T10:00:00Z",
        }
        self.links = [{"name": "RiverSwarm.zip", "url": FILE}]
        self.dest = None
        self.files = {}
        self.tag = {"type": "tag", "sha": TAG_OBJ}
        self.canonical_oid = TAG_OBJ
        self.peeled = {"type": "commit", "sha": SHA}
        self.calls = []
        self.interrupt = False

    def pages(self, url):
        self.calls.append(("GET", url))
        if url == PROJECT + "/releases":
            return [copy.deepcopy(self.src)]
        if url == GITHUB + "/releases":
            return [self.dest.copy()] if self.dest else []
        if url == GITHUB + "/releases/42/assets":
            return list(self.files.values())
        if url == PROJECT + "/releases/" + self.src["tag_name"] + "/assets/links":
            return self.links.copy()
        raise AssertionError(url)

    def json(self, method, url, value=None):
        self.calls.append((method, url))
        if (method, url) == ("GET", PROJECT + "/releases/" + self.src["tag_name"]):
            return copy.deepcopy(self.src)
        if url.startswith(GITHUB + "/git/ref/tags/"):
            return {"object": self.tag}
        if url.startswith(PROJECT + "/repository/tags/"):
            return {"target": self.canonical_oid}
        if url == GITHUB + "/git/tags/" + TAG_OBJ:
            return {"object": self.peeled}
        if (method, url) == ("POST", GITHUB + "/releases"):
            assert self.dest is None and value["draft"]
            self.dest = {"id": 42, **value}
            return self.dest.copy()
        if (method, url) == ("PATCH", GITHUB + "/releases/42"):
            if self.interrupt:
                raise MirrorError("Simulated interruption")
            self.dest.update(value)
            return self.dest.copy()
        if (method, url) == ("DELETE", GITHUB + "/releases/assets/101"):
            del self.files["RiverSwarm.zip"]
            return None
        raise AssertionError((method, url))

    @contextmanager
    def asset(self, url):
        assert url == FILE
        yield io.BytesIO(CONTENTS), len(CONTENTS), "sha256:" + hashlib.sha256(CONTENTS).hexdigest()

    def upload(self, url, file, size):
        self.calls.append(("UPLOAD", url))
        assert url.startswith("https://uploads.github.com/repos/cpjet64/RiverSwarm/releases/42/assets?")
        name = parse_qs(urlsplit(url).query)["name"][0]
        assert name not in self.files
        data = file.read()
        assert len(data) == size
        self.files[name] = {
            "id": 101, "name": name, "state": "uploaded", "size": size,
            "digest": "sha256:" + hashlib.sha256(data).hexdigest(),
        }
        return self.files[name]

    def writes(self):
        return [x for x in self.calls if x[0] != "GET"]


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.api = Services()

    def test_release_bytes_notes_tag_and_idempotence(self):
        self.assertEqual(reconcile(self.api, NOW), 1)
        self.assertFalse(self.api.dest["draft"])
        self.assertTrue(self.api.dest["prerelease"])
        self.assertEqual(self.api.dest["body"], self.api.src["description"])
        self.assertEqual(self.api.dest["name"], self.api.src["name"])
        self.assertEqual(self.api.dest["tag_name"], self.api.src["tag_name"])
        self.assertEqual(self.api.files["RiverSwarm.zip"]["size"], len(CONTENTS))
        self.api.calls.clear()
        reconcile(self.api, NOW)
        self.assertEqual(self.api.writes(), [])

    def test_resume_after_uploaded_bytes_before_publication_and_edit_notes(self):
        self.api.interrupt = True
        with self.assertRaisesRegex(MirrorError, "interruption"):
            reconcile(self.api, NOW)
        self.assertTrue(self.api.dest["draft"])
        self.api.interrupt = False
        self.api.calls.clear()
        reconcile(self.api, NOW)
        self.assertEqual([op for op, _ in self.api.writes()], ["PATCH"])
        self.api.src["description"] = "Edited notes"
        self.api.calls.clear()
        reconcile(self.api, NOW)
        self.assertEqual(self.api.dest["body"], "Edited notes")
        self.assertEqual([op for op, _ in self.api.writes()], ["PATCH"])

    def test_lightweight_tags_and_future_release_without_github_access(self):
        self.api.src["released_at"] = "2032-01-01T00:00:00Z"
        self.assertEqual(reconcile(self.api, NOW), 0)
        self.assertEqual(self.api.calls, [("GET", PROJECT + "/releases")])
        self.api.src["released_at"] = "2026-01-01T00:00:00Z"
        self.api.src["tag_name"] = "v1.0.0"
        self.api.tag = {"type": "commit", "sha": SHA}
        self.api.canonical_oid = SHA
        reconcile(self.api, NOW)
        self.assertFalse(self.api.dest["prerelease"])

    def test_tag_conflict_and_cycle_do_not_create_release(self):
        for target in ({"type": "commit", "sha": "c" * 40}, self.api.tag):
            self.api.peeled = target
            with self.assertRaises(MirrorError):
                reconcile(self.api, NOW)
            self.assertEqual(self.api.writes(), [])

    def test_foreign_draft_preserved(self):
        self.api.dest = {"id": 42, "tag_name": self.api.src["tag_name"], "draft": True, "body": "Mine"}
        with self.assertRaisesRegex(MirrorError, "separate GitHub draft"):
            reconcile(self.api, NOW)
        self.assertEqual(self.api.writes(), [])

    def test_distinct_annotation_at_identical_commit_blocks_publication(self):
        self.api.canonical_oid = "c" * 40
        with self.assertRaisesRegex(MirrorError, "raw tag object"):
            reconcile(self.api, NOW)
        self.assertEqual(self.api.writes(), [])

    def test_source_note_edit_during_upload_keeps_release_private(self):
        upload = self.api.upload

        def update_while_uploading(*args):
            self.api.src["description"] = "Corrected while uploading"
            return upload(*args)

        self.api.upload = update_while_uploading
        with self.assertRaisesRegex(MirrorError, "changed during transfer"):
            reconcile(self.api, NOW)
        self.assertTrue(self.api.dest["draft"])
        self.assertNotIn("PATCH", [op for op, _ in self.api.writes()])

    def test_source_link_edit_during_upload_keeps_release_private(self):
        upload = self.api.upload

        def replace_link(*args):
            self.api.links = [dict(self.api.links[0], url=FILE.replace("/v1/", "/v2/"))]
            return upload(*args)

        self.api.upload = replace_link
        with self.assertRaisesRegex(MirrorError, "assets changed"):
            reconcile(self.api, NOW)
        self.assertTrue(self.api.dest["draft"])

    def test_conflicts_preserve_existing_assets(self):
        reconcile(self.api, NOW)
        self.api.calls.clear()
        self.api.files["RiverSwarm.zip"]["digest"] = "sha256:" + "1" * 64
        with self.assertRaisesRegex(MirrorError, "Asset conflict"):
            reconcile(self.api, NOW)
        self.api.files["other.exe"] = {"name": "other.exe"}
        with self.assertRaisesRegex(MirrorError, "absent"):
            reconcile(self.api, NOW)
        self.assertEqual(self.api.writes(), [])

    def test_own_draft_can_recover_starter(self):
        self.api.interrupt = True
        with self.assertRaises(MirrorError):
            reconcile(self.api, NOW)
        self.api.files["RiverSwarm.zip"].update({"state": "starter", "size": 0, "digest": None})
        self.api.interrupt = False
        self.api.calls.clear()
        reconcile(self.api, NOW)
        self.assertEqual([op for op, _ in self.api.writes()], ["DELETE", "UPLOAD", "PATCH"])

    def test_empty_starter_on_published_release_resumes_new_asset(self):
        reconcile(self.api, NOW)
        self.api.calls.clear()
        self.api.files["RiverSwarm.zip"].update({"state": "starter", "size": 0, "digest": None})
        reconcile(self.api, NOW)
        self.assertEqual([op for op, _ in self.api.writes()], ["DELETE", "UPLOAD"])

    def test_historical_failure_keeps_job_red_and_new_release_is_published(self):
        old = dict(self.api.src, tag_name="v0.9", commit={"id": "c" * 40},
                   released_at="2026-09-01T10:00:00Z")
        pages = self.api.pages
        self.api.pages = lambda url: [old, self.api.src] if url == PROJECT + "/releases" else pages(url)
        with self.assertRaisesRegex(MirrorError, "v0.9.*different commit"):
            reconcile(self.api, NOW)
        self.assertFalse(self.api.dest["draft"])
        self.assertEqual(self.api.dest["tag_name"], self.api.src["tag_name"])

    def test_foreign_and_duplicate_links_fail_before_creating_draft(self):
        self.api.links.append(self.api.links[0].copy())
        with self.assertRaisesRegex(MirrorError, "duplicate"):
            reconcile(self.api, NOW)
        self.api.links.pop()
        self.api.links[0]["url"] = "https://evil.example/collect"
        with self.assertRaisesRegex(MirrorError, "outside"):
            reconcile(self.api, NOW)
        self.assertEqual(self.api.writes(), [])

    def test_published_release_requires_github_identity(self):
        client = Client("job", None)
        client.pages = lambda url: [self.api.src] if url.startswith(PROJECT) else Client.pages(client, url)
        with self.assertRaisesRegex(MirrorError, "RIVERSWARM_GITHUB_TOKEN"):
            reconcile(client, NOW)

    def test_reject_cross_project_credentials_and_encoded_traversal(self):
        for url in (FILE.replace("/337/", "/2/"), FILE.replace("https:", "http:"),
                    FILE.replace("gitlab.curtpme.com", "gitlab.curtpme.com@evil.example"),
                    FILE + "?token=something", FILE + "/%2e%2e/a", FILE + "/%252e%252e/a"):
            self.assertFalse(allowed_asset(url), url)
