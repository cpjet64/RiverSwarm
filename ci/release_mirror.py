"""Reconcile published RiverSwarm releases from canonical GitLab to GitHub."""

import errno
import os
import re
import sys
from datetime import datetime, timezone
from urllib.parse import quote, urlencode

from release_http import Client, GITHUB, PROJECT, UPLOADS, MirrorError, StatusError, allowed_asset
from verified_release import verified_release
from release_contract import initial_preview, prerelease


def tag_segment(tag):
    if (not tag or tag.endswith(("/", ".")) or ".." in tag or "@{" in tag
            or re.search(r"[\x00-\x20\x7f~^:?*\[\\]", tag)
            or any(not part or part.startswith(".") or part.endswith(".lock") for part in tag.split("/"))):
        raise MirrorError("Invalid release tag.")
    return quote(tag, safe="")


def checked_id(record):
    value = record["id"]
    if type(value) is not int or value < 1:
        raise MirrorError("Invalid numeric ID from GitHub.")
    return value


def verified_target(client, tag, expected):
    if not re.fullmatch("[a-f0-9]{40}", expected):
        raise MirrorError("Invalid GitLab commit identity.")
    obj = client.json("GET", f"{GITHUB}/git/ref/tags/{tag_segment(tag)}")["object"]
    canonical = client.json("GET", f"{PROJECT}/repository/tags/{tag_segment(tag)}")
    if canonical["target"] != obj["sha"]:
        raise MirrorError(f"GitHub's raw tag object for {tag} differs from GitLab.")
    seen = set()
    while obj["type"] == "tag":
        sha = obj["sha"]
        if not re.fullmatch("[a-f0-9]{40}", sha) or sha in seen or len(seen) >= 32:
            raise MirrorError("Invalid annotated GitHub tag chain.")
        seen.add(sha)
        obj = client.json("GET", f"{GITHUB}/git/tags/{sha}")["object"]
    if obj["type"] != "commit" or obj["sha"] != expected:
        raise MirrorError(f"GitHub tag {tag} resolves to a different commit.")
    return canonical


def by_name(rows):
    items = {}
    for row in rows:
        name = row["name"]
        if not name or name in items or any(ord(c) < 32 for c in name) or "/" in name or "\\" in name:
            raise MirrorError("Invalid or duplicate asset filename.")
        items[name] = row
    return items


def verify_bytes(asset, name, size, digest):
    if (asset["name"] != name or asset["state"] != "uploaded"
            or asset["size"] != size or asset.get("digest") != digest):
        raise MirrorError(f"Asset conflict for {name}.")


def files_for(client, tag):
    rows = client.pages(f"{PROJECT}/releases/{tag_segment(tag)}/assets/links")
    files = by_name(rows)
    if any(not allowed_asset(row["url"]) for row in files.values()):
        raise MirrorError("A release links outside RiverSwarm's permitted asset locations.")
    return files


def confirm_source(client, src, sources):
    tag = src["tag_name"]
    latest = client.json("GET", f"{PROJECT}/releases/{tag_segment(tag)}")
    keys = ("name", "tag_name", "description", "released_at")
    if (any(src.get(key) != latest.get(key) for key in keys)
            or src["commit"]["id"] != latest["commit"]["id"] or latest.get("upcoming_release")):
        raise MirrorError(f"GitLab release {tag} changed during transfer.")
    current = files_for(client, tag)
    if {k: r["url"] for k, r in current.items()} != {k: r["url"] for k, r in sources.items()}:
        raise MirrorError(f"GitLab assets changed during transfer for {tag}.")


def empty_starter(asset):
    return asset["state"] == "starter" and asset["size"] == 0 and asset.get("digest") is None


def copy_assets(client, rid, sources, open_asset):
    directory = f"{GITHUB}/releases/{rid}/assets"
    current = by_name(client.pages(directory))
    if current.keys() - sources.keys():
        raise MirrorError("GitHub has assets absent from the canonical release.")
    expected = {}
    # Check all previously uploaded bytes before adding anything to the destination.
    for name in sorted(sources, key=lambda key: key not in current or empty_starter(current[key])):
        existing = current.get(name)
        with open_asset(name, sources[name]["url"]) as (file, size, digest):
            if existing and empty_starter(existing):
                client.json("DELETE", f"{GITHUB}/releases/assets/{checked_id(existing)}")
                existing = None
            if existing is None:
                url = f"{UPLOADS}/releases/{rid}/assets?" + urlencode({"name": name})
                existing = client.upload(url, file, size)
            verify_bytes(existing, name, size, digest)
            expected[name] = size, digest
    refreshed = by_name(client.pages(directory))
    if refreshed.keys() != expected.keys():
        raise MirrorError("GitHub's final asset list differs from GitLab.")
    for name, (size, digest) in expected.items():
        verify_bytes(refreshed[name], name, size, digest)


def confirm_tag(client, src, baseline):
    tag = src["tag_name"]
    refreshed = verified_target(client, tag, src["commit"]["id"])
    if (refreshed["target"] != baseline["target"]
            or refreshed.get("protected") != baseline.get("protected")):
        raise MirrorError(f"GitLab tag identity or protection changed during transfer for {tag}.")


def publish_verified(client, src, dst, sources, open_asset, raw):
    tag = src["tag_name"]
    commit = src["commit"]["id"]
    marker = f"<!-- RiverSwarm GitLab project 337 staging {commit} -->"
    meta = {
        "name": src["name"], "body": src.get("description") or "",
        "prerelease": prerelease(tag),
    }
    if dst is None:
        dst = client.json("POST", f"{GITHUB}/releases", {
            **meta, "tag_name": tag, "target_commitish": commit, "body": marker, "draft": True,
        })
    if dst["draft"] and dst.get("body") != marker:
        raise MirrorError(f"A separate GitHub draft already exists for {tag}.")
    rid = checked_id(dst)
    copy_assets(client, rid, sources, open_asset)
    if dst["draft"] or any(dst.get(key) != value for key, value in meta.items()):
        confirm_source(client, src, sources)
        confirm_tag(client, src, raw)
        result = client.json("PATCH", f"{GITHUB}/releases/{rid}", {
            **meta, "draft": False, "make_latest": "false" if meta["prerelease"] else "legacy",
        })
        if result["draft"] or any(result.get(key) != value for key, value in meta.items()):
            raise MirrorError(f"GitHub metadata verification failed for {tag}.")
    if initial_preview(tag[1:]):
        try:
            latest = client.json("GET", f"{GITHUB}/releases/latest")
        except StatusError as exc:
            if exc.status != 404:
                raise
        else:
            if latest["tag_name"] == tag:
                raise MirrorError("The Windows development preview appears in GitHub's stable channel.")


def reconcile_one(client, src, dst, gate):
    raw = verified_target(client, src["tag_name"], src["commit"]["id"])
    sources = files_for(client, src["tag_name"])
    with gate(client, src, sources, raw) as open_asset:
        confirm_source(client, src, sources)
        confirm_tag(client, src, raw)
        publish_verified(client, src, dst, sources, open_asset, raw)


def reconcile(client, now, *, gate=verified_release):
    published = []
    for src in client.pages(f"{PROJECT}/releases"):
        when = datetime.fromisoformat(src["released_at"].replace("Z", "+00:00"))
        if when <= now and not src.get("upcoming_release", False):
            published.append((when, src))
    if not published:
        return 0
    destinations = {}
    for dst in client.pages(f"{GITHUB}/releases"):
        if dst["tag_name"] in destinations:
            raise MirrorError("Multiple GitHub releases share a tag.")
        destinations[dst["tag_name"]] = dst
    failures = []
    for _, src in sorted(published, key=lambda pair: pair[0]):
        try:
            reconcile_one(client, src, destinations.get(src["tag_name"]), gate)
        except MirrorError as exc:
            failures.append(f"{src['tag_name']}: {exc}")
    if failures:
        raise MirrorError("\n".join(failures))
    return len(published)


def main():
    client = Client(os.getenv("CI_JOB_TOKEN"), os.getenv("RIVERSWARM_GITHUB_TOKEN"))
    try:
        count = reconcile(client, datetime.now(timezone.utc))
    except MirrorError as exc:
        print(f"Release sync failed: {exc}", file=sys.stderr)
        return 1
    except OSError as exc:
        if exc.errno in (errno.ENOSPC, getattr(errno, "EDQUOT", -1)) or getattr(exc, "winerror", 0) in (39, 112):
            print("Release sync stopped because the workspace has insufficient storage.", file=sys.stderr)
        else:
            print("Release sync failed while reading or writing release bytes.", file=sys.stderr)
        return 1
    except (KeyError, TypeError, ValueError):
        print("Release sync failed to read the expected API data or release bytes.", file=sys.stderr)
        return 1
    print(f"Verified {count} published GitLab release(s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
