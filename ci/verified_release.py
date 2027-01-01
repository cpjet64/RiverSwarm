"""Prepare one complete verified, immutable local snapshot before publishing bytes."""

import errno
import hashlib
import os
import subprocess
from contextlib import contextmanager
from pathlib import Path

from git_transport import scratch_repository, terminate_tree
from release_contract import (
    PROOF_DIGEST, PROOF_NOTES, PROOF_OBJECT, PROOF_SHA, PROOF_TAG, PROOF_URL,
    RECORD, artifact_url, historical_notes, release_title, source_job, validate_record, version_of,
)
from release_http import MAX_ASSET, MirrorError


def verify_native(folder, version, commit):
    if os.name != "nt":
        raise MirrorError("Windows release verification requires the protected Windows runner.")
    repo = Path(__file__).resolve().parents[1]
    shells = [
        Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe",
        Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe",
    ]
    configured = os.environ.get("RIVERSWARM_VERIFIER_SHELL")
    pwsh = Path(configured) if configured else next((p for p in shells if p.is_file()), shells[0])
    if pwsh not in shells or not pwsh.is_file():
        raise MirrorError("Use the installed Windows PowerShell or PowerShell 7 to verify releases.")
    env = {key: os.environ[key] for key in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT",
           "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "LOCALAPPDATA", "APPDATA", "USERPROFILE",
           "TEMP", "TMP", "DOTNET_ROOT", "PROCESSOR_ARCHITECTURE") if key in os.environ}
    args = [str(pwsh), "-NoLogo", "-NoProfile", "-NonInteractive", "-File",
            str(repo / "ci/verify-windows-release.ps1"), "-Directory", str(folder.resolve()),
            "-Version", version, "-SourceCommit", commit]
    with subprocess.Popen(args, cwd=repo, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as proc:
        try:
            output, error = proc.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            terminate_tree(proc, env)
            raise MirrorError("Windows release verification timed out.") from None
        except BaseException:
            terminate_tree(proc, env)
            raise
    messages = (output + error).lower()
    if proc.returncode == 28 or (proc.returncode and any(pattern in messages for pattern in (
            b"not enough space", b"disk full", b"disk is full", b"no space left", b"disk quota exceeded"))):
        raise OSError(errno.ENOSPC, "Insufficient storage during Windows release verification.")
    if proc.returncode:
        raise MirrorError("Windows signature, private publisher trust or package inspection failed.")


class Snapshot:
    def __init__(self, directory):
        self.directory = directory
        self.digests = {}

    def collect(self, client, name, url, limit=MAX_ASSET):
        digest = hashlib.sha256()
        size = 0
        with client.open("GET", url, is_asset=True) as stream, (self.directory / name).open("xb") as file:
            length = stream.headers.get("Content-Length")
            if length is not None and (not length.isdecimal() or int(length) > limit):
                raise MirrorError("Release file has invalid or excessive Content-Length.")
            while chunk := stream.read(1024 * 1024):
                size += len(chunk)
                if size > limit:
                    raise MirrorError("Release file exceeds its size limit.")
                file.write(chunk)
                digest.update(chunk)
            if length is not None and size != int(length):
                raise MirrorError("Incomplete release asset.")
        self.digests[name] = {"size": size, "sha256": digest.hexdigest()}

    @contextmanager
    def open(self, name, _url):
        info = self.digests[name]
        with (self.directory / name).open("rb") as stream:
            yield stream, info["size"], "sha256:" + info["sha256"]


def proof_snapshot(client, src, sources, raw, snapshot):
    if (src["commit"]["id"] != PROOF_SHA or raw["target"] != PROOF_OBJECT
            or src.get("name") != "RiverSwarm mirror verification" or src.get("description") != PROOF_NOTES
            or set(sources) != {"mirror-proof.txt"} or sources["mirror-proof.txt"]["url"] != PROOF_URL):
        raise MirrorError("Unrecognized historical mirror proof.")
    snapshot.collect(client, "mirror-proof.txt", PROOF_URL, limit=107)
    if snapshot.digests["mirror-proof.txt"] != {"size": 107, "sha256": PROOF_DIGEST}:
        raise MirrorError("The historical mirror proof asset changed.")


def software_snapshot(client, src, sources, raw, snapshot):
    version = version_of(src["tag_name"])
    commit = src["commit"]["id"]
    if not raw.get("protected") or src["name"] != release_title(version):
        raise MirrorError("Software releases require a protected tag and canonical title.")
    if src.get("description") != historical_notes(client, commit, version):
        raise MirrorError("Release notes differ from the tagged changelog.")
    job = source_job(sources, version)
    for name in (RECORD, RECORD + ".cat"):
        snapshot.collect(client, name, artifact_url(job, name), limit=1024**2)
    expected = validate_record((snapshot.directory / RECORD).read_bytes(), job, commit, version)
    for name, row in sources.items():
        snapshot.collect(client, name, row["url"])
        if snapshot.digests[name] != expected[name]:
            raise MirrorError("Release bytes differ from their candidate provenance.")
    verify_native(snapshot.directory, version, commit)


@contextmanager
def verified_release(client, src, sources, raw):
    cache = Path(".ci-cache")
    cache.mkdir(exist_ok=True)
    with scratch_repository(cache, prefix="release-check-") as directory:
        snapshot = Snapshot(directory)
        if src["tag_name"] == PROOF_TAG:
            proof_snapshot(client, src, sources, raw, snapshot)
        else:
            software_snapshot(client, src, sources, raw, snapshot)
        yield snapshot.open
