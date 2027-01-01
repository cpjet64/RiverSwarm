"""Publish only the verified candidate from the protected Windows release job."""

import json
import os
import re
import sys
from urllib.parse import quote, urlencode

from release_contract import (
    JOB, OUTPUT, RECORD, artifact_url, assets_for, historical_notes, release_title, small_file,
    validate_record,
)
from release_http import Client, PROJECT, MirrorError, StatusError
from release_mirror import files_for
from verified_release import verified_release
from windows_candidate import admission, validate_metadata_commit


def current_release(client, endpoint):
    try:
        return client.json("GET", endpoint)
    except StatusError as exc:
        if exc.status == 404:
            return None
        raise


def assert_published(client, release, expected, sources):
    if not release or any(release.get(key) != expected[key] for key in ("name", "tag_name", "description")):
        raise MirrorError("GitLab release metadata conflicts with the reviewed source.")
    if release["commit"]["id"] != expected["commit"]["id"]:
        raise MirrorError("The GitLab release points to another commit.")
    actual = files_for(client, expected["tag_name"])
    if {name: r["url"] for name, r in actual.items()} != {name: r["url"] for name, r in sources.items()}:
        raise MirrorError("The GitLab release has different assets.")


def candidate_pointer(client, raw, version, commit, parent):
    labels = [line for line in (raw.get("message") or "").splitlines() if line.startswith("Windows candidate job:")]
    if labels:
        if len(labels) != 1 or not re.fullmatch(r"Windows candidate job: [1-9][0-9]{0,17}", labels[0]):
            raise MirrorError("Invalid immutable job ID in the candidate tag annotation.")
        known_job = int(labels[0].split()[-1])
        pointer = small_file(client, artifact_url(known_job, RECORD))
    else:
        known_job = None
        query = urlencode({"job": JOB, "search_recent_successful_pipelines": "true"})
        pointer = small_file(client, f"{PROJECT}/jobs/artifacts/main/raw/{OUTPUT}/{RECORD}?{query}")
    record = json.loads(pointer)
    job = record["job_id"]
    validate_record(pointer, job, commit, version)
    if (record["source_parent"] != parent or (known_job is not None and known_job != job)
            or pointer != small_file(client, artifact_url(job, RECORD))):
        raise MirrorError("The main candidate pointer does not match the immutable job evidence.")
    return job


def promote(client, version, commit, parent):
    tag = "v" + version
    raw = client.json("GET", f"{PROJECT}/repository/tags/{quote(tag, safe='')}")
    if not raw.get("protected") or raw["commit"]["id"] != commit:
        raise MirrorError("The protected GitLab tag changed.")
    job = candidate_pointer(client, raw, version, commit, parent)
    sources = {name: {"name": name, "url": artifact_url(job, name), "link_type": "package"}
               for name in assets_for(version)}
    expected = {
        "name": release_title(version), "tag_name": tag, "description": historical_notes(client, commit, version),
        "commit": {"id": commit},
    }
    endpoint = f"{PROJECT}/releases/{quote(tag, safe='')}"
    with verified_release(client, expected, sources, raw):
        prior = current_release(client, endpoint)
        if prior is None:
            current = client.json("GET", f"{PROJECT}/repository/tags/{quote(tag, safe='')}")
            if (not current.get("protected") or current.get("target") != raw["target"]
                    or current["commit"]["id"] != commit):
                raise MirrorError("The protected GitLab tag changed during candidate verification.")
            # The tag must already exist. Never supply a fallback ref to create a tag.
            client.json("POST", PROJECT + "/releases", {
                "tag_name": tag, "name": expected["name"], "description": expected["description"],
                "assets": {"links": list(sources.values())},
            })
        assert_published(client, current_release(client, endpoint), expected, sources)
    print(f"Verified GitLab release {tag} from protected candidate job {job} at {commit}.")


if __name__ == "__main__":
    try:
        version, commit = admission("tag")
        promote(Client(os.getenv("CI_JOB_TOKEN"), None), version, commit, validate_metadata_commit(version, commit))
    except (MirrorError, KeyError, TypeError, ValueError, OSError) as exc:
        sys.exit(str(exc) if isinstance(exc, MirrorError) else "Windows release promotion failed.")
