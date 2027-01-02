"""Guard signing admission and record immutable Windows release-candidate bytes."""

import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlencode

from release_contract import JOB, OUTPUT, RECORD, assets_for, notes_for, small_file, version_of
from release_http import Client, PROJECT, MirrorError


def repository(*args):
    options = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}
    result = subprocess.run(["git", *args], capture_output=True, timeout=30, check=False, **options)
    if result.returncode:
        raise MirrorError("Could not verify local source Git history.")
    return result.stdout


def admission(kind):
    env = os.environ
    if (env.get("CI_PROJECT_ID") != "337" or env.get("CI_PIPELINE_SOURCE") != "push"
            or env.get("CI_COMMIT_REF_PROTECTED") != "true" or env.get("CI_DEFAULT_BRANCH") != "main"):
        raise MirrorError("Windows signing and publication require a protected project 337 push.")
    commit = env["CI_COMMIT_SHA"]
    if not re.fullmatch("[0-9a-f]{40}", commit) or repository("rev-parse", "HEAD").decode().strip() != commit:
        raise MirrorError("The checkout is not the exact pipeline SHA.")
    if kind == "tag":
        return version_of(env["CI_COMMIT_TAG"]), commit
    if env.get("CI_COMMIT_BRANCH") != "main" or env.get("CI_JOB_NAME") != JOB or env.get("CI_COMMIT_TAG"):
        raise MirrorError("Only the protected main Windows candidate job can request signing.")
    subject = repository("show", "-s", "--format=%s", "HEAD").decode().strip()
    prefix = "Prepare Windows release "
    if not subject.startswith(prefix):
        raise MirrorError("The commit does not request a Windows release candidate.")
    return version_of(subject[len(prefix):]), commit


def version_line(text, filename):
    pattern = (r'(?ms)^\[package\]\n(?:(?!^\[).)*?^version = "([^"\n]+)"$' if filename == "Cargo.toml"
               else r'(?m)^\[\[package\]\]\nname = "riverswarm"\nversion = "([^"\n]+)"$')
    matches = list(re.finditer(pattern, text))
    if len(matches) != 1:
        raise MirrorError(f"Could not identify the RiverSwarm version in {filename}.")
    return matches[0].span(1)


def normalize_cargo(text, filename, version=None):
    text = text.replace("\r\n", "\n")
    start, end = version_line(text, filename)
    if version is not None and text[start:end] != version:
        raise MirrorError(f"{filename} does not declare the candidate version.")
    return text[:start] + "<version>" + text[end:]


def validate_metadata_commit(version, commit):
    parents = repository("rev-list", "--parents", "-1", commit).decode().split()
    if len(parents) != 2:
        raise MirrorError("A candidate needs exactly one qualified source parent.")
    parent = parents[1]
    paths = repository("diff", "--name-only", "-z", parent, commit).decode().rstrip("\0").split("\0")
    if "CHANGELOG.md" not in paths or set(paths) - {"CHANGELOG.md", "Cargo.toml", "Cargo.lock"}:
        raise MirrorError("The preparation commit must change only release metadata and the changelog.")
    for filename in ("Cargo.toml", "Cargo.lock"):
        old = repository("show", f"{parent}:{filename}").decode()
        new = repository("show", f"{commit}:{filename}").decode()
        if normalize_cargo(old, filename) != normalize_cargo(new, filename, version):
            raise MirrorError(f"Non-version changes to {filename} are forbidden in a candidate.")
    notes_for(repository("show", f"{commit}:CHANGELOG.md").decode(), version)
    return parent


def qualified_parent(client, parent):
    for job in ("debian-protected", "macos-protected", "windows-protected"):
        query = urlencode({"job": job, "search_recent_successful_pipelines": "true"})
        url = f"{PROJECT}/jobs/artifacts/main/raw/verified-source.sha?{query}"
        if small_file(client, url).decode().strip() != parent:
            raise MirrorError(f"{job} has not qualified the exact source parent.")


def file_info(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return {"size": path.stat().st_size, "sha256": digest.hexdigest()}


def candidate(mode):
    version, commit = admission("candidate")
    parent = validate_metadata_commit(version, commit)
    if mode == "preflight":
        qualified_parent(Client(os.getenv("CI_JOB_TOKEN"), None), parent)
        print(version)
        return
    if mode != "record":
        raise MirrorError("Unknown Windows candidate operation.")
    root = Path(OUTPUT)
    names = assets_for(version)
    if {item.name for item in root.iterdir()} != set(names):
        raise MirrorError("Candidate output must contain only the Windows setup EXE, portable ZIP and their catalogs.")
    metadata = {
        "schema": 1, "project_id": 337, "ref": "main", "job_name": JOB,
        "job_id": int(os.environ["CI_JOB_ID"]), "pipeline_id": int(os.environ["CI_PIPELINE_ID"]),
        "version": version, "commit": commit, "source_parent": parent,
        "assets": {name: file_info(root / name) for name in names},
    }
    with (root / RECORD).open("x", encoding="utf-8", newline="\n") as file:
        json.dump(metadata, file, ensure_ascii=True, indent=2)
        file.write("\n")


if __name__ == "__main__":
    try:
        candidate(sys.argv[1])
    except (MirrorError, KeyError, ValueError, OSError, IndexError) as exc:
        sys.exit(str(exc) if isinstance(exc, MirrorError) else "Windows candidate preparation failed.")
