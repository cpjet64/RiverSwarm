import hashlib
import io
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock
from urllib.error import HTTPError

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))

from release_http import Client, GITHUB, PROJECT, MirrorError


class Response(io.BytesIO):
    def __init__(self, data, headers=None):
        super().__init__(data)
        self.headers = headers or {}


class TransportTests(unittest.TestCase):
    def setUp(self):
        self.client = Client("gitlab-test-token", "github-test-token")
        self.client.opener = Mock()
        self.source = PROJECT + "/packages/generic/app/1/App.zip"

    def test_publication_headers_are_bound_to_intended_provider(self):
        self.client.opener.open.side_effect = [Response(b"{}"), Response(b"{}")]
        self.client.json("GET", PROJECT + "/releases")
        self.client.json("GET", GITHUB + "/releases")
        first, second = [call.args[0] for call in self.client.opener.open.call_args_list]
        self.assertEqual(first.get_header("Job-token"), "gitlab-test-token")
        self.assertIsNone(first.get_header("Authorization"))
        self.assertEqual(second.get_header("Authorization"), "Bearer github-test-token")
        self.assertIsNone(second.get_header("Job-token"))

    def test_cross_origin_and_sibling_project_redirects_stop_before_second_request(self):
        for target in ("https://evil.example/asset", PROJECT.replace("/337", "/222") + "/file"):
            redirect = HTTPError(self.source, 302, "Redirect", {"Location": target}, Response(b""))
            self.client.opener.open.reset_mock()
            self.client.opener.open.side_effect = redirect
            with self.assertRaisesRegex(MirrorError, "untrusted asset redirect"):
                with self.client.asset(self.source):
                    self.fail("redirect was followed")
            self.assertEqual(self.client.opener.open.call_count, 1)

    def test_streamed_asset_checks_content_and_length(self):
        body = b"first block\x00last block"
        self.client.opener.open.side_effect = [
            Response(body, {"Content-Length": str(len(body))}),
            Response(body, {"Content-Length": str(len(body) + 1)}),
        ]
        with self.client.asset(self.source) as (file, size, digest):
            self.assertEqual(file.read(), body)
            self.assertEqual(size, len(body))
            self.assertEqual(digest, "sha256:" + hashlib.sha256(body).hexdigest())
        with self.assertRaisesRegex(MirrorError, "ended early"):
            with self.client.asset(self.source):
                self.fail("truncated input was accepted")

    def test_trusted_project_redirect_reads_expected_bytes(self):
        next_url = self.source.replace("/1/", "/2/")
        self.client.opener.open.side_effect = [
            HTTPError(self.source, 302, "Moved", {"Location": next_url}, Response(b"")),
            Response(b"next", {"Content-Length": "4"}),
        ]
        with self.client.asset(self.source) as (file, size, digest):
            self.assertEqual((file.read(), size), (b"next", 4))
            self.assertEqual(digest, "sha256:" + hashlib.sha256(b"next").hexdigest())
        calls = [c.args[0] for c in self.client.opener.open.call_args_list]
        self.assertEqual([req.full_url for req in calls], [self.source, next_url])
        self.assertTrue(all(req.get_header("Job-token") == "gitlab-test-token" for req in calls))

    def test_pagination_reads_every_page_from_the_same_endpoint(self):
        self.client.opener.open.side_effect = [
            Response(json.dumps(list(range(100))).encode()), Response(b"[100]"),
        ]
        self.assertEqual(list(self.client.pages(PROJECT + "/releases")), list(range(101)))
        requests = [call.args[0].full_url for call in self.client.opener.open.call_args_list]
        self.assertEqual(requests, [PROJECT + f"/releases?per_page=100&page={n}" for n in (1, 2)])

    def test_api_redirects_cannot_forward_publication_credentials(self):
        target = GITHUB + "/releases"
        self.client.opener.open.side_effect = HTTPError(
            target, 307, "Redirect", {"Location": "https://other.example"}, Response(b"")
        )
        with self.assertRaisesRegex(MirrorError, "HTTP 307"):
            self.client.json("POST", target, {"draft": True})
        self.assertEqual(self.client.opener.open.call_count, 1)
