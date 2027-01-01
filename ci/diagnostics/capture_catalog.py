"""Quarantine one bounded CAT response to the fixed Windows-only diagnostic.

Recognition here permits private forensic inspection. It grants no publisher
trust and cannot satisfy a release gate.
"""

import hashlib
import os
import re
import stat
import sys
from pathlib import Path


LIMIT = 256 * 1024
SIGNED_DATA = bytes.fromhex("2a864886f70d010702")
CATALOG_CTL = bytes.fromhex("2b0601040182370a01")


def tlvs(data):
    """Read bounded, definite-length fields without sorting or rewriting any SET."""
    pos = 0
    while pos < len(data):
        start = pos
        if pos + 2 > len(data):
            raise ValueError("Truncated field.")
        tag, length = data[pos:pos + 2]
        pos += 2
        if length & 128:
            count = length & 127
            if not 1 <= count <= 3 or pos + count > len(data) or not data[pos]:
                raise ValueError("Invalid field length.")
            length = int.from_bytes(data[pos:pos + count], "big")
            if length < 128:
                raise ValueError("Nonminimal field length.")
            pos += count
        if pos + length > len(data):
            raise ValueError("Field extends past its container.")
        yield tag, data[pos:pos + length], data[start:pos + length]
        pos += length


def exactly(data, tags):
    values = list(tlvs(data))
    if [v[0] for v in values] != tags:
        raise ValueError("Unexpected catalog structure.")
    return [v[1] for v in values]


def catalog(data, require_signer):
    if not 0 < len(data) <= LIMIT:
        raise ValueError("Unexpected catalog size.")
    outer, = exactly(data, [0x30])
    oid, wrapped = exactly(outer, [0x06, 0xa0])
    if oid != SIGNED_DATA:
        raise ValueError("Response is not PKCS#7 SignedData.")
    signed_data, = exactly(wrapped, [0x30])
    fields = list(tlvs(signed_data))
    tags = [f[0] for f in fields]
    if tags not in ([2, 0x31, 0x30, 0x31], [2, 0x31, 0x30, 0xa0, 0x31]):
        raise ValueError("Unexpected SignedData fields.")
    content_type, encapsulated = exactly(fields[2][1], [6, 0xa0])
    if content_type != CATALOG_CTL:
        raise ValueError("SignedData does not contain a Windows catalog.")
    inner = list(tlvs(encapsulated))
    if len(inner) != 1 or inner[0][0] not in (0x30, 0x04):
        raise ValueError("Unrecognized catalog content.")
    ctl = inner[0][2] if inner[0][0] == 0x30 else inner[0][1]
    exactly(ctl, [0x30])
    signers = list(tlvs(fields[-1][1]))
    certs = list(tlvs(fields[3][1])) if len(fields) == 5 else []
    if require_signer:
        if len(signers) != 1 or signers[0][0] != 0x30 or not signers[0][1] or not certs:
            raise ValueError("Response lacks a single catalog signer and certificate set.")
        signer = list(tlvs(signers[0][1]))
        layout = [entry[0] for entry in signer]
        if layout not in ([2, 0x30, 0x30, 0xa0, 0x30, 4], [2, 0x30, 0x30, 0xa0, 0x30, 4, 0xa1]):
            raise ValueError("Unexpected Authenticode signer fields.")
        if not signer[5][1] or len(certs) > 32 or any(tag != 0x30 for tag, _, _ in certs):
            raise ValueError("Unexpected certificate set.")
    elif signers or certs:
        raise ValueError("The probe input must be an unsigned catalog.")
    return ctl, [encoded for _, _, encoded in certs]


def recognized(original, received, publisher):
    baseline, _ = catalog(original, False)
    returned, certs = catalog(received, True)
    if baseline != returned or publisher not in certs:
        raise ValueError("The response does not contain the exact fixed CTL and public publisher certificate.")


def job_scope(root, env):
    required = {"GITLAB_CI": "true", "CI_PROJECT_ID": "337", "CI_PROJECT_PATH": "cpjet64/riverswarm",
                "CI_RUNNER_ID": "15", "CI_COMMIT_REF_PROTECTED": "true", "CI_PIPELINE_SOURCE": "push",
                "CI_COMMIT_BRANCH": "main", "CI_COMMIT_REF_NAME": "main", "CI_JOB_MANUAL": "true",
                "CI_JOB_NAME": "windows-catalog-diagnostic", "CI_PROJECT_VISIBILITY": "private"}
    if (os.name != "nt" or any(env.get(k) != v for k, v in required.items())
            or not re.fullmatch("[a-f0-9]{40}", env.get("CI_COMMIT_SHA", ""))
            or not env.get("CI_PROJECT_DIR") or Path(env["CI_PROJECT_DIR"]).resolve() != root):
        raise ValueError("Capture is restricted to the protected Windows diagnostic.")


def checked_file(root, path, limit):
    relative = path.relative_to(root)
    if ".." in relative.parts:
        raise ValueError("Unexpected evidence path.")
    cursor = root
    for component in relative.parts:
        cursor = cursor / component
        if cursor.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError("Unexpected reparse point.")
    with path.open("rb") as file:
        info = os.fstat(file.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise ValueError("Expected a bounded regular evidence file.")
        result = file.read(limit + 1)
        if len(result) != info.st_size:
            raise ValueError("Evidence file changed size.")
        return result


def capture(root, received_path, receipt, input_hash):
    job_scope(root, os.environ)
    scratch = root / ".ci-cache/catalog-diagnostic"
    if (received_path.parent != scratch or not re.fullmatch(r"\.sign-[a-f0-9]{32}\.cat", received_path.name)
            or not re.fullmatch("audit-[a-f0-9]{32}", receipt) or not re.fullmatch("[a-f0-9]{64}", input_hash)):
        raise ValueError("Unexpected catalog or receipt identity.")
    original = checked_file(root, scratch / "release.cat", LIMIT)
    if hashlib.sha256(original).hexdigest() != input_hash:
        raise ValueError("The original catalog differs from the one submitted.")
    response = checked_file(root, received_path, LIMIT)
    publisher = checked_file(root, root / "ci/signing/certs/publisher.der", 32 * 1024)
    recognized(original, response, publisher)
    # A fresh, private workspace and exclusive creations prevent a stale or
    # partial file from becoming the job's one downloadable diagnostic.
    prepared = scratch / "inspected.cat"
    with prepared.open("xb") as staging:
        staging.write(response)
    dist = root / "dist"
    dist.mkdir()
    output = dist / "catalog-diagnostics"
    output.mkdir()
    prepared.rename(output / "returned.cat")
    print(f"Quarantined rejected CAT: {len(response)} bytes; SHA256 {hashlib.sha256(response).hexdigest()}; {receipt}.")


if __name__ == "__main__":
    try:
        capture(Path(__file__).resolve().parents[2], Path(sys.argv[1]), sys.argv[2], sys.argv[3])
    except (ValueError, OSError, IndexError) as exc:
        sys.exit(str(exc) if isinstance(exc, ValueError) else "Could not retain the bounded catalog diagnostic.")
