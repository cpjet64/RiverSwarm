"""Bounded HTTPS client for the RiverSwarm release job."""

import hashlib
import json
import re
from contextlib import contextmanager
from tempfile import TemporaryFile
from urllib.error import HTTPError, URLError
from urllib.parse import unquote, urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener


GITLAB = "https://gitlab.curtpme.com"
PROJECT = GITLAB + "/api/v4/projects/337"
GITHUB = "https://api.github.com/repos/cpjet64/RiverSwarm"
UPLOADS = "https://uploads.github.com/repos/cpjet64/RiverSwarm"
MAX_ASSET = 2 * 1024**3 - 1


class MirrorError(RuntimeError):
    pass


class StatusError(MirrorError):
    def __init__(self, method, status):
        super().__init__(f"{method} failed with HTTP {status}.")
        self.status = status


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def allowed_asset(url):
    """Only trusted files belonging to this GitLab project may leave it."""
    parts = urlsplit(url)
    if (parts.scheme, parts.netloc) != ("https", "gitlab.curtpme.com"):
        return False
    if parts.query or parts.fragment or any(ord(c) < 32 for c in url):
        return False
    path = unquote(parts.path)
    if (any(s in (".", "..") for s in path.split("/")) or any(c in path for c in "\\%?#")
            or any(ord(c) < 32 or ord(c) == 127 for c in path)):
        return False
    api = r"/api/v4/projects/(?:337|cpjet64/riverswarm)"
    return bool(
        re.fullmatch(api + r"/packages/generic/[^/]+/[^/]+/.+", path)
        or re.fullmatch(api + r"/jobs/[0-9]+/artifacts(?:/.+)?", path)
        or re.fullmatch(r"/cpjet64/riverswarm/(?:-/)?uploads/[0-9a-fA-F]{32}/[^/]+", path)
        or re.fullmatch(r"/cpjet64/riverswarm/-/jobs/[0-9]+/artifacts/(?:raw/.+|download)", path)
    )


class Client:
    def __init__(self, gitlab_token, github_token):
        self.gitlab_token = gitlab_token
        self.github_token = github_token
        self.opener = build_opener(NoRedirect())

    def _headers(self, url, is_asset):
        if (allowed_asset(url) if is_asset else url.startswith(PROJECT + "/")):
            if not self.gitlab_token:
                raise MirrorError("GitLab CI job authentication is required.")
            return {"JOB-TOKEN": self.gitlab_token}
        if not is_asset and url.startswith((GITHUB + "/", UPLOADS + "/")):
            if not self.github_token:
                raise MirrorError("A published release needs RIVERSWARM_GITHUB_TOKEN.")
            return {
                "Authorization": "Bearer " + self.github_token,
                "Accept": "application/vnd.github+json",
                "X-GitHub-Api-Version": "2022-11-28",
            }
        raise MirrorError("Refusing a URL outside the trusted RiverSwarm endpoints.")

    def open(self, method, url, data=None, headers=None, *, is_asset=False):
        for _ in range(6):
            auth = self._headers(url, is_asset)
            req = Request(url, data=data, method=method, headers={**auth, **(headers or {})})
            try:
                return self.opener.open(req, timeout=60)
            except HTTPError as exc:
                with exc:
                    if is_asset and method == "GET" and exc.code in (301, 302, 303, 307, 308):
                        location = exc.headers.get("Location")
                        if location and allowed_asset(urljoin(url, location)):
                            url = urljoin(url, location)
                            continue
                        raise MirrorError("Refused an untrusted asset redirect.") from None
                    raise StatusError(method, exc.code) from None
            except (OSError, URLError):
                raise MirrorError(f"{method} failed to reach the release service.") from None
        raise MirrorError("Too many asset redirects.")

    @staticmethod
    def decode(response):
        limit = 32 * 1024**2
        with response:
            body = response.read(limit + 1)
        if len(body) > limit:
            raise MirrorError("Release API response exceeded 32 MiB.")
        return json.loads(body) if body else None

    def json(self, method, url, value=None):
        body = None if value is None else json.dumps(value).encode()
        return self.decode(self.open(method, url, body, {"Content-Type": "application/json"}))

    def pages(self, url):
        page = 1
        while True:
            rows = self.json("GET", f"{url}?per_page=100&page={page}")
            if not isinstance(rows, list):
                raise MirrorError("Expected a paginated array.")
            yield from rows
            if len(rows) < 100:
                return
            page += 1

    @contextmanager
    def asset(self, url):
        digest = hashlib.sha256()
        size = 0
        with TemporaryFile(dir=".") as file:
            with self.open("GET", url, is_asset=True) as source:
                expected = source.headers.get("Content-Length")
                if expected is not None and int(expected) > MAX_ASSET:
                    raise MirrorError("Asset exceeds the GitHub release file size limit.")
                while chunk := source.read(1024 * 1024):
                    size += len(chunk)
                    if size > MAX_ASSET:
                        raise MirrorError("Asset exceeds the GitHub release file size limit.")
                    digest.update(chunk)
                    file.write(chunk)
                if expected is not None and size != int(expected):
                    raise MirrorError("Source asset download ended early.")
            file.seek(0)
            yield file, size, "sha256:" + digest.hexdigest()

    def upload(self, url, file, size):
        return self.decode(self.open("POST", url, file, {
            "Content-Type": "application/octet-stream", "Content-Length": str(size),
        }))
