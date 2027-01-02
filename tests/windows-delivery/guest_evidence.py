"""Read-only consistency check for the Windows Alpine boot receipts.

Use trusted local captures and independently obtained executable digests. This
checks what a set of receipts demonstrates, without authenticating its origin.
"""

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import sys

ISO = "93ccf2243ee4fc19c78063774f92ff3d328390bae76bda5bfeaf42db46ce5059"
LOADER = "e6e2f195b6312d4c394b97da921bb17b707cd30105da2d40f5bd2a7d726c718f"
KERNEL = "8ce908a8cb28d55adcacacf8a16609fa400e07a8826f0084ae5b13b8cb91b9ab"
ENGINES = {"native": "whpx", "software": "tcg"}
BOOT_ID = r"[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    data = dict(pairs)
    require(len(data) == len(pairs), "Duplicate receipt field")
    return data


def read(path):
    with path.open("rb") as source:
        raw = source.read(65537)
    require(len(raw) <= 65536, "Oversize receipt")
    return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique)


def timestamp(value):
    result = datetime.fromisoformat(value.removesuffix("Z") + "+00:00" if value.endswith("Z") else value)
    require(result.utcoffset() == timezone.utc.utcoffset(None), "Expected a UTC timestamp")
    return result


def digest(value):
    require(re.fullmatch("[a-f0-9]{64}", value), "Invalid SHA-256 digest")
    return value


def positive(value):
    return type(value) is int and value > 0


def identity(report, mode, cli, qemu):
    require(report["riverswarm_sha256"] == digest(cli.lower()), "Different RiverSwarm build")
    require(report["qemu_sha256"] == digest(qemu.lower()), "Different QEMU build")
    require(report["accel"] == mode and mode in ENGINES, "Wrong accelerator selection")
    require(re.fullmatch("[a-f0-9]{32}", report["id"]), "Unexpected VM ID")


def check_boots(boots, mode, count):
    require(type(boots) is list and len(boots) == count, "Incomplete boot history")
    seen = set()
    for i, boot in enumerate(boots):
        require(boot["phase"] == ("install", "mutate", "verify", "verify")[i], "Wrong boot order")
        require(boot["disk_only"] is (i > 0), "Unexpected boot media")
        require(boot["accelerator"] == ENGINES[mode], "Accelerator changed")
        require(boot["shutdown"] == "guest-shutdown", "Missing clean guest shutdown")
        require(positive(boot["cli_pid"]) and positive(boot["elapsed_ms"]), "Invalid process evidence")
        kernel = boot["boot_id"]
        require(re.fullmatch(BOOT_ID, kernel) and kernel not in seen, "Invalid or reused kernel boot ID")
        seen.add(kernel)
        first = digest(boot["first_sha256"])
        require(first == boots[0]["first_sha256"], "First guest file changed")
        second = boot["second_sha256"]
        if i == 0:
            require(second == "-", "Second file predates its creation")
        else:
            require(digest(second) != first and second == boots[1]["second_sha256"],
                    "Second guest file missing, identical or changed")


def report_header(report, kept):
    require(report["schema"] == "riverswarm.windows.alpine.v1", "Unknown receipt format")
    require(report["stage"] == "complete", "Test did not finish")
    require(report["status"] == ("passed-kept" if kept else "passed"), "Unsuccessful boot test")
    require(report["deleted"] is (not kept), "Wrong cleanup state")
    require(re.fullmatch("rsboot-[a-f0-9]{12}", report["name"]), "Unexpected test VM name")
    require(timestamp(report["started_utc"]) < timestamp(report["completed_utc"]), "Invalid test times")
    media = report["installer"]
    require(media["IsoSha256"] == ISO and media["LoaderSha256"] == LOADER, "Unrecognized fixture")
    require(media["KernelSha256"] == KERNEL, "Unexpected installed kernel")
    digest(media["InstallerSha256"])


def check_restart(before, after):
    report_header(before, True)
    check_boots(before["boots"], before["accel"], 3)
    for key in ("id", "name", "accel", "installer", "riverswarm_sha256", "qemu_sha256", "windows_boot_utc"):
        require(before[key] == after[key], f"Changed {key} across Windows restart")
    require(before["boots"] == after["boots"][:3], "The retained boot history differs")
    require(before["restarted_windows_boot_utc"] is None, "Unexpected earlier restart")
    require(timestamp(before["windows_boot_utc"]) <= timestamp(before["started_utc"]),
            "Invalid initial Windows boot time")
    restarted = timestamp(after["restarted_windows_boot_utc"])
    require(timestamp(before["completed_utc"]) < restarted <= timestamp(after["started_utc"]),
            "Missing intervening Windows restart")


def check_controls(controls, guest_id):
    require(controls["id"] != guest_id, "Control test reused the persistence disk")
    require(controls["status"] == "passed" and controls["deleted"] is True, "Control test incomplete")
    timestamp(controls["completed_utc"])
    for name, interrupted in (("control", False), ("crash", True)):
        case = controls[name]
        require(case["manager_interrupted"] is interrupted, "Control phase mismatch")
        require(case["engine_exited"] is True, "Engine outlived the manager")
        require(positive(case["manager_pid"]) and positive(case["engine_pid"])
                and case["manager_pid"] != case["engine_pid"], "Missing process pair")


def verify(final, mode, cli, qemu, before=None, controls=None):
    identity(final, mode, cli, qemu)
    report_header(final, False)
    count = 4 if before is not None else 3
    check_boots(final["boots"], mode, count)
    if before is not None:
        identity(before, mode, cli, qemu)
        check_restart(before, final)
    else:
        require(final["windows_boot_utc"] is None and final["restarted_windows_boot_utc"] is None,
                "Provide both receipts to verify a host restart")
    if controls is not None:
        identity(controls, mode, cli, qemu)
        check_controls(controls, final["id"])
    return dict(boots=count, accelerator=ENGINES[mode], persistent_files=2,
                windows_restarted=before is not None, controls_checked=controls is not None)


def main():
    if os.name != "nt":
        raise SystemExit("Use this Windows test on Windows.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--before-restart", type=Path)
    parser.add_argument("--controls", type=Path)
    parser.add_argument("--accel", required=True, choices=ENGINES)
    parser.add_argument("--cli-sha256", required=True)
    parser.add_argument("--qemu-sha256", required=True)
    args = parser.parse_args()
    try:
        result = verify(read(args.receipt), args.accel, args.cli_sha256, args.qemu_sha256,
                        read(args.before_restart) if args.before_restart else None,
                        read(args.controls) if args.controls else None)
    except (OSError, ValueError, KeyError, IndexError, AttributeError, TypeError, RecursionError) as error:
        print(f"Evidence rejected ({type(error).__name__}): {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
