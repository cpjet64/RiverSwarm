"""Windows release policy shared by protected candidate, promotion and mirror jobs."""

import json
import re
from datetime import date
from urllib.parse import quote

from release_http import PROJECT, MirrorError


CORE = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
IDENTIFIERS = r"[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*"
SEMVER = re.compile(rf"v({CORE})(?:-({IDENTIFIERS}))?(?:\+({IDENTIFIERS}))?")
JOB = "windows-release-candidate"
OUTPUT = "dist/windows-release"
RECORD = "candidate-record.json"
PROOF_TAG = "v0.0.0-mirrorcheck.1"
PROOF_SHA = "61ff1262068a0f1d1c6db55ccedc89fa1172a21d"
PROOF_OBJECT = "f5e2022bc3f747c68a58c55ccb954ef3c12c4a9f"
PROOF_DIGEST = "cf88290a418afe195f6c6d62f5a88c25e30dbf321ab3807e07aa5c087def00c3"
PROOF_URL = PROJECT + "/packages/generic/riverswarm-mirror-check/0.0.0-mirrorcheck.1/mirror-proof.txt"
PROOF_NOTES = ("This prerelease checks automatic distribution from GitLab to GitHub. "
               "The attached text file identifies the verification run.\n\n"
               "SHA-256 of mirror-proof.txt: " + PROOF_DIGEST)
PREVIEW = ("Windows development preview — for disposable test environments only. "
           "Do not use this release with live VMs, production workloads, or valuable VM data.")


def version_of(tag):
    # Match the desktop updater's 128-byte version limit and Rust SemVer's u64 core.
    if isinstance(tag, str) and len(tag) > 129:
        raise MirrorError("Windows release versions must fit the updater's 128-byte limit.")
    match = SEMVER.fullmatch(tag) if isinstance(tag, str) else None
    if not match or (match[2] and any(p.isdigit() and p.startswith("0") and len(p) > 1
                                      for p in match[2].split("."))):
        raise MirrorError("Windows release tags must be valid v-prefixed SemVer versions.")
    if any(int(number) >= 2**64 for number in match[1].split(".")):
        raise MirrorError("A release version component exceeds Rust SemVer's u64 range.")
    return tag[1:]


def assets_for(version):
    stem = f"RiverSwarm-{version}-windows-x64"
    return tuple(stem + suffix for suffix in ("-setup.exe", "-setup.exe.cat", ".zip", ".zip.cat"))


def release_title(version):
    suffix = " Windows development preview" if initial_preview(version) else ""
    return f"RiverSwarm {version}{suffix}"


def initial_preview(version):
    return version.split("+")[0].split("-")[0] == "0.1.0"


def prerelease(tag):
    version = version_of(tag)
    return initial_preview(version) or "-" in version.split("+")[0]


def notes_for(markdown, version):
    parts = re.split(r"^## ", markdown.replace("\r\n", "\n"), flags=re.MULTILINE)[1:]
    matching = [part for part in parts if part.startswith(f"[{version}] ")]
    if len(matching) != 1:
        raise MirrorError("CHANGELOG.md must contain exactly one section for the release.")
    title, _, notes = matching[0].partition("\n")
    if not re.fullmatch(r"\[" + re.escape(version) + r"\] - [0-9]{4}-[0-9]{2}-[0-9]{2}", title):
        raise MirrorError("The release changelog heading needs an ISO release date.")
    try:
        date.fromisoformat(title[-10:])
    except ValueError:
        raise MirrorError("Invalid changelog release date.") from None
    if not notes.strip():
        raise MirrorError("Release notes cannot be empty.")
    notes = notes.strip()
    if initial_preview(version) and notes.splitlines()[0] != PREVIEW:
        raise MirrorError("The first public Windows preview requires its explicit live-use warning.")
    return notes


def small_file(client, url):
    with client.open("GET", url) as response:
        data = response.read(1024**2 + 1)
    if len(data) > 1024**2:
        raise MirrorError("Release metadata exceeds 1 MiB.")
    return data


def historical_notes(client, commit, version):
    if not re.fullmatch("[0-9a-f]{40}", commit):
        raise MirrorError("Invalid release source commit.")
    raw = small_file(client, f"{PROJECT}/repository/files/CHANGELOG.md/raw?ref={commit}")
    try:
        markdown = raw.decode("utf-8")
    except UnicodeError:
        raise MirrorError("The release changelog is not UTF-8.") from None
    return notes_for(markdown, version)


def artifact_url(job, name):
    if type(job) is not int or job <= 0:
        raise MirrorError("Invalid Windows release candidate job ID.")
    return f"{PROJECT}/jobs/{job}/artifacts/{OUTPUT}/{quote(name, safe='')}"


def source_job(sources, version):
    if set(sources) != set(assets_for(version)):
        raise MirrorError("The release must contain the signed Windows setup EXE, portable ZIP and both catalogs.")
    job_ids = set()
    for name, row in sources.items():
        match = re.fullmatch(re.escape(PROJECT) + r"/jobs/([1-9][0-9]*)/artifacts/.+", row["url"])
        if not match or row["url"] != artifact_url(int(match[1]), name):
            raise MirrorError("Release assets must use exact protected candidate job artifact URLs.")
        job_ids.add(int(match[1]))
    if len(job_ids) != 1:
        raise MirrorError("The release assets come from different candidate jobs.")
    return job_ids.pop()


def validate_record(data, job, commit, version):
    try:
        record = json.loads(data)
    except (UnicodeError, ValueError):
        raise MirrorError("Malformed Windows candidate provenance.") from None
    if (not isinstance(record, dict) or type(record.get("job_id")) is not int
            or type(record.get("schema")) is not int or record.get("schema") != 1
            or record.get("project_id") != 337 or record.get("ref") != "main"
            or record.get("version") != version or record.get("commit") != commit
            or record.get("job_id") != job or record.get("job_name") != JOB
            or type(record.get("pipeline_id")) is not int or record["pipeline_id"] < 1
            or not re.fullmatch("[0-9a-f]{40}", str(record.get("source_parent", "")))):
        raise MirrorError("Candidate provenance does not match the project, version, job and commit.")
    files = record.get("assets", {})
    if not isinstance(files, dict) or set(files) != set(assets_for(version)):
        raise MirrorError("Candidate provenance has an unexpected asset inventory.")
    for details in files.values():
        if (not isinstance(details, dict) or type(details.get("size")) is not int or details["size"] < 1
                or not re.fullmatch("[0-9a-f]{64}", str(details.get("sha256", "")))):
            raise MirrorError("Candidate provenance contains an invalid size or digest.")
    return files
