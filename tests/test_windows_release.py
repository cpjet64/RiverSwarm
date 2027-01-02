import hashlib
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch

if os.name != "nt":
    raise unittest.SkipTest("Windows release validation")

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))

from promote_windows import candidate_pointer, promote
from release_contract import (
    JOB, PREVIEW, PROOF_DIGEST, PROOF_NOTES, PROOF_OBJECT, PROOF_SHA, PROOF_TAG, PROOF_URL,
    RECORD, artifact_url, assets_for, notes_for, prerelease, release_title, validate_record, version_of,
)
from release_http import GITHUB, PROJECT, MirrorError, StatusError
from release_mirror import reconcile as reconcile_all
from test_release_mirror import NOW, SHA, TAG_OBJ, Services, already_verified
from verified_release import verified_release
from windows_candidate import admission, candidate, normalize_cargo, qualified_parent, validate_metadata_commit


VERSION = "0.1.0"
PARENT = "d" * 40
NOTES = PREVIEW + "\n\n- Windows x64 setup executable and portable ZIP."
PREVIEW_ASSETS = (
    "RiverSwarm-0.1.0-windows-x64-setup.exe", "RiverSwarm-0.1.0-windows-x64-setup.exe.cat",
    "RiverSwarm-0.1.0-windows-x64.zip", "RiverSwarm-0.1.0-windows-x64.zip.cat",
)


class Response(io.BytesIO):
    def __init__(self, content):
        super().__init__(content)
        self.headers = {"Content-Length": str(len(content))}


class Candidate(Services):
    def __init__(self):
        super().__init__()
        self.src.update(tag_name="v0.1.0", name=release_title(VERSION), description=NOTES)
        self.raw = {"target": TAG_OBJ, "protected": True, "commit": {"id": SHA}}
        self.names = PREVIEW_ASSETS
        self.links = [{"name": name, "url": artifact_url(17, name)} for name in self.names]
        self.bytes = {row["url"]: row["name"].encode() for row in self.links}
        self.record = {
            "schema": 1, "job_id": 17, "job_name": JOB, "project_id": 337, "ref": "main",
            "pipeline_id": 10, "version": VERSION, "commit": SHA, "source_parent": PARENT,
            "assets": {name: {"size": len(name), "sha256": hashlib.sha256(name.encode()).hexdigest()}
                       for name in self.names},
        }
        self.bytes[artifact_url(17, RECORD)] = json.dumps(self.record).encode()
        self.bytes[artifact_url(17, RECORD + ".cat")] = b"fixture-catalog"
        self.source_notes = ("## [0.1.0] - 2027-01-01\n\n" + NOTES + "\n").encode()
        self.stable = None
        self.prior = None

    def open(self, method, url, **_kwargs):
        if method != "GET":
            raise AssertionError(method)
        if "/repository/files/CHANGELOG.md/raw?" in url:
            return Response(self.source_notes)
        if "/jobs/artifacts/main/raw/" in url:
            return Response(self.bytes[artifact_url(17, RECORD)])
        return Response(self.bytes[url])

    def json(self, method, url, value=None):
        if method == "GET" and url.startswith(PROJECT + "/repository/tags/"):
            return self.raw.copy()
        if method == "GET" and url == GITHUB + "/releases/latest":
            if self.stable is None:
                raise StatusError(method, 404)
            return {"tag_name": self.stable}
        if method == "POST" and url == PROJECT + "/releases":
            self.prior = dict(value, commit={"id": SHA})
            self.calls.append((method, url))
            return self.prior
        return super().json(method, url, value)


class WindowsReleaseTests(unittest.TestCase):
    def setUp(self):
        self.api = Candidate()

    def test_windows_semver_and_preview_channel(self):
        for tag in ("v0.0.0", "v256.256.65536", "v18446744073709551615.1.1",
                    "v0.1.1-rc.1", "v5.2.0-x-y+00.23", "v1.0.0+" + "a" * 122):
            self.assertEqual(version_of(tag), tag[1:])
        for tag in ("1.0.0", "v01.0.0", "v0.00.1", "v1.0.01", "v1.0.0-rc.01",
                    "v1.0.0-rc..3", "v1.0", "v0.18446744073709551616.0", "v1.0.0+" + "a" * 123):
            with self.subTest(tag=tag), self.assertRaises(MirrorError):
                version_of(tag)
        self.assertTrue(prerelease("v0.1.0"))
        self.assertTrue(prerelease("v1.2.3-rc.1"))
        self.assertFalse(prerelease("v1.2.3+build.00"))
        self.assertIn("development preview", release_title(VERSION))

    def test_changelog_is_the_exact_source_of_preview_notes(self):
        md = self.api.source_notes.decode()
        self.assertEqual(notes_for(md, VERSION), NOTES)
        for invalid in (md.replace(PREVIEW, "Ready for general use"), md + md,
                        md.replace("2027-01-01", "Unreleased"), md.replace("01-01", "02-31")):
            with self.assertRaises(MirrorError):
                notes_for(invalid, VERSION)
        template = (Path(__file__).resolve().parents[1] / "CHANGELOG.md").read_text(encoding="utf-8")
        self.assertIn(PREVIEW, template)

    def test_metadata_only_cargo_check_and_qualified_parent(self):
        manifest = '[package]\nname = "riverswarm"\nversion = "0.1.0"\n\n[dependencies]\n'
        lock = '[[package]]\nname = "riverswarm"\nversion = "0.1.0"\n'
        for text, filename in ((manifest, "Cargo.toml"), (lock, "Cargo.lock")):
            self.assertEqual(normalize_cargo(text.replace(VERSION, VERSION + "-dev"), filename),
                             normalize_cargo(text, filename, VERSION))
            with self.assertRaises(MirrorError):
                normalize_cargo(text, filename, "0.2.0")
        self.api.open = lambda _method, url: Response((PARENT if "debian" in url else SHA).encode())
        with self.assertRaisesRegex(MirrorError, "macos-protected"):
            qualified_parent(self.api, PARENT)
        self.api.open = lambda _method, url: Response((SHA if "windows" in url else PARENT).encode())
        with self.assertRaisesRegex(MirrorError, "windows-protected"):
            qualified_parent(self.api, PARENT)
        self.api.open = lambda _method, _url: Response(PARENT.encode())
        qualified_parent(self.api, PARENT)

    def test_signing_requires_exact_protected_main_metadata_commit(self):
        env = {"CI_PROJECT_ID": "337", "CI_PIPELINE_SOURCE": "push", "CI_COMMIT_REF_PROTECTED": "true",
               "CI_DEFAULT_BRANCH": "main", "CI_COMMIT_BRANCH": "main", "CI_JOB_NAME": JOB, "CI_COMMIT_SHA": SHA}
        git_values = [SHA.encode(), b"Prepare Windows release v0.1.0"]
        with patch.dict(os.environ, env, clear=True), patch("windows_candidate.repository", side_effect=git_values):
            self.assertEqual(admission("candidate"), (VERSION, SHA))
        for field, wrong in (("CI_COMMIT_REF_PROTECTED", "false"), ("CI_COMMIT_BRANCH", "topic"),
                             ("CI_JOB_NAME", "ordinary"), ("CI_PROJECT_ID", "9")):
            with patch.dict(os.environ, dict(env, **{field: wrong}), clear=True):
                with patch("windows_candidate.repository", return_value=SHA.encode()), self.assertRaises(MirrorError):
                    admission("candidate")
        metadata = b"CHANGELOG.md\0Cargo.toml\0src/main.rs\0"
        with patch("windows_candidate.repository", side_effect=[(SHA + " " + PARENT).encode(), metadata]):
            with self.assertRaisesRegex(MirrorError, "only release metadata"):
                validate_metadata_commit(VERSION, SHA)

    def test_signed_evidence_must_match_all_asset_bytes_and_exact_job(self):
        sources = {r["name"]: r for r in self.api.links}
        with patch("verified_release.verify_native") as native:
            with verified_release(self.api, self.api.src, sources, self.api.raw) as opened:
                native.assert_called_once()
                for name in self.api.names:
                    with opened(name, None) as (stream, size, digest):
                        self.assertEqual(stream.read(), name.encode())
                        self.assertEqual((len(name), hashlib.sha256(name.encode()).hexdigest()), (size, digest[7:]))
            self.api.bytes[self.api.links[-1]["url"]] += b"tampered"
            with self.assertRaisesRegex(MirrorError, "provenance"):
                with verified_release(self.api, self.api.src, sources, self.api.raw):
                    self.fail("Changed release bytes passed validation")
            self.assertEqual(native.call_count, 1)

    def test_candidate_receipt_records_only_the_four_canonical_distributions_and_catalogs(self):
        self.assertEqual(assets_for(VERSION), PREVIEW_ASSETS)
        with tempfile.TemporaryDirectory(dir=Path.cwd()) as workspace:
            folder = Path(workspace)
            for name in PREVIEW_ASSETS:
                (folder / name).write_bytes(self.api.bytes[artifact_url(17, name)])
            stale = folder / "RiverSwarm-0.1.0-windows-x64.msi"
            stale.write_bytes(b"retired installer")
            with ExitStack() as mocks:
                mocks.enter_context(patch("windows_candidate.OUTPUT", folder))
                mocks.enter_context(patch("windows_candidate.admission", return_value=(VERSION, SHA)))
                mocks.enter_context(patch("windows_candidate.validate_metadata_commit", return_value=PARENT))
                mocks.enter_context(patch.dict(os.environ, {"CI_JOB_ID": "17", "CI_PIPELINE_ID": "10"}))
                with self.assertRaisesRegex(MirrorError, "only the Windows setup EXE"):
                    candidate("record")
                self.assertFalse((folder / RECORD).exists())
                stale.unlink()
                candidate("record")
            evidence = validate_record((folder / RECORD).read_bytes(), 17, SHA, VERSION)
            self.assertEqual(evidence, self.api.record["assets"])

    def test_mirror_uploads_only_the_verified_setup_zip_and_catalog_bytes(self):
        api = self.api
        uploaded = {}
        store_asset = api.upload

        def upload(url, stream, size):
            contents = stream.read()
            asset = store_asset(url, io.BytesIO(contents), size)
            uploaded[asset["name"]] = contents
            return asset

        api.upload = upload
        for name in PREVIEW_ASSETS:
            contents = b"\0" + name.encode() + b"\xff"
            api.bytes[artifact_url(17, name)] = contents
            api.record["assets"][name] = {"size": len(contents), "sha256": hashlib.sha256(contents).hexdigest()}
        api.bytes[artifact_url(17, RECORD)] = json.dumps(api.record).encode()
        with patch("verified_release.verify_native") as verifier:
            self.assertEqual(reconcile_all(api, NOW), 1)
            verifier.assert_called_once()
        self.assertEqual(set(api.files), set(PREVIEW_ASSETS))
        for name in PREVIEW_ASSETS:
            exact = api.bytes[artifact_url(17, name)]
            self.assertEqual(uploaded[name], exact)
            self.assertEqual(api.files[name]["size"], len(exact))
            self.assertEqual(api.files[name]["digest"], "sha256:" + hashlib.sha256(exact).hexdigest())
        self.assertEqual(api.dest["body"], NOTES)
        self.assertTrue(api.dest["prerelease"])
        self.assertEqual(api.dest["make_latest"], "false")

    def test_msi_links_or_old_signed_inventory_fail_before_any_public_upload(self):
        for location in ("link", "receipt"):
            api = Candidate()
            for original in PREVIEW_ASSETS[:2]:
                legacy = original.replace("-setup.exe", ".msi")
                if location == "receipt":
                    api.record["assets"][legacy] = api.record["assets"].pop(original)
                else:
                    row = next(item for item in api.links if item["name"] == original)
                    row.update(name=legacy, url=artifact_url(17, legacy))
            api.bytes[artifact_url(17, RECORD)] = json.dumps(api.record).encode()
            with self.subTest(location=location), patch("verified_release.verify_native") as verifier:
                with self.assertRaises(MirrorError):
                    reconcile_all(api, NOW)
                verifier.assert_not_called()
                self.assertEqual(api.writes(), [])

    def test_unsupported_unsigned_or_malformed_releases_never_create_github_draft(self):
        for change in ("missing", "job", "notes", "decode", "json", "protect", "trust"):
            api = Candidate()
            if change == "missing":
                api.links.pop()
            elif change == "job":
                api.links[0]["url"] = artifact_url(99, api.names[0])
            elif change == "notes":
                api.src["description"] = "For live use"
            elif change == "decode":
                api.source_notes = b"\xfe"
            elif change == "json":
                api.bytes[artifact_url(17, RECORD)] = b"null"
            elif change == "protect":
                api.raw["protected"] = False
            with self.subTest(change=change), patch("verified_release.verify_native", side_effect=MirrorError("untrusted")):
                with self.assertRaises(MirrorError):
                    reconcile_all(api, NOW)
            self.assertEqual(api.writes(), [])

    def test_original_exception_cannot_publish_changed_proof_or_extra_files(self):
        api = self.api
        api.src.update(tag_name=PROOF_TAG, name="RiverSwarm mirror verification",
                       description=PROOF_NOTES, commit={"id": PROOF_SHA})
        sources = {"mirror-proof.txt": {"url": PROOF_URL}}
        original = (b"RiverSwarm GitLab-to-GitHub verification\nRun c15208ab-3480-4973-bc5b-49c95c83bc7f\n"
                    b"Tag v0.0.0-mirrorcheck.1\n")
        api.bytes[PROOF_URL] = original
        with verified_release(api, api.src, sources, {"target": PROOF_OBJECT}) as opened:
            with opened("mirror-proof.txt", None) as (handle, size, digest):
                self.assertEqual((handle.read(), size, digest), (original, 107, "sha256:" + PROOF_DIGEST))
        api.bytes[PROOF_URL] = b"z" * 107
        self.assertNotEqual(hashlib.sha256(api.bytes[PROOF_URL]).hexdigest(), PROOF_DIGEST)
        for contents, raw in ((sources, {"target": PROOF_OBJECT}), (sources, {"target": TAG_OBJ}),
                              (dict(sources, extra={}), {"target": PROOF_OBJECT})):
            with self.assertRaises(MirrorError):
                with verified_release(api, api.src, contents, raw):
                    self.fail("Substituted proof was accepted")

    def test_record_rejects_invalid_shapes_before_verification(self):
        cases = [b"null", b"garbage", b"[]", json.dumps(dict(self.api.record, commit=PARENT)).encode(),
                 json.dumps(dict(self.api.record, assets=[])).encode(), b"\xff"]
        for data in cases:
            with self.assertRaises(MirrorError):
                validate_record(data, 17, SHA, VERSION)

    def test_annotation_selects_specific_job_and_rejects_moving_pointer(self):
        self.assertEqual(candidate_pointer(self.api, {"message": "Windows candidate job: 17"},
                                           VERSION, SHA, PARENT), 17)
        with self.assertRaisesRegex(MirrorError, "annotation"):
            candidate_pointer(self.api, {"message": "Windows candidate job: -1"}, VERSION, SHA, PARENT)
        with self.assertRaises(MirrorError):
            candidate_pointer(self.api, {}, VERSION, PARENT, SHA)

    def test_preserves_first_preview_channel_even_with_numeric_tag(self):
        api = self.api
        # Isolate destination channel metadata from the independent signature gate.
        api.links = Services().links
        reconcile_all(api, NOW, gate=already_verified)
        self.assertTrue(api.dest["prerelease"])
        self.assertEqual(api.dest["make_latest"], "false")
        self.assertEqual(api.dest["body"], NOTES)
        api.stable = "v0.1.0"
        with self.assertRaisesRegex(MirrorError, "stable channel"):
            reconcile_all(api, NOW, gate=already_verified)

    def test_changed_protection_or_annotation_prevents_publication_after_upload(self):
        for change in ("protection", "annotation"):
            api = Candidate()
            api.links = Services().links
            upload = api.upload

            def upload_then_change(*args):
                result = upload(*args)
                if change == "protection":
                    api.raw["protected"] = False
                else:
                    api.raw["target"] = SHA
                    api.tag = {"type": "commit", "sha": SHA}
                return result

            api.upload = upload_then_change
            with self.assertRaisesRegex(MirrorError, "identity or protection"):
                reconcile_all(api, NOW, gate=already_verified)
            self.assertTrue(api.dest["draft"])

    def test_tag_change_during_promotion_does_not_create_canonical_release(self):
        api = self.api
        get = api.json

        def promote_api(method, url, value=None):
            if method == "GET" and url == PROJECT + "/releases/v0.1.0":
                raise StatusError(method, 404)
            return get(method, url, value)

        api.json = promote_api
        with patch("verified_release.verify_native", side_effect=lambda *_: api.raw.update(target=PARENT)):
            with self.assertRaisesRegex(MirrorError, "tag changed during"):
                promote(api, VERSION, SHA, PARENT)
        self.assertEqual(api.writes(), [])

    def test_same_verified_candidate_publishes_once_and_retains_changelog_report(self):
        api = self.api
        get = api.json

        def promote_api(method, url, value=None):
            if method == "GET" and url == PROJECT + "/releases/v0.1.0":
                if api.prior is None:
                    raise StatusError(method, 404)
                return api.prior
            return get(method, url, value)

        api.json = promote_api
        with patch("verified_release.verify_native"):
            promote(api, VERSION, SHA, PARENT)
            promote(api, VERSION, SHA, PARENT)
        self.assertEqual(api.writes(), [("POST", PROJECT + "/releases")])
        self.assertEqual(api.prior["description"], NOTES)
        self.assertEqual([link["url"] for link in api.prior["assets"]["links"]],
                         [artifact_url(17, name) for name in self.api.names])
