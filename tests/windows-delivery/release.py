"""Verify a RiverSwarm Windows release using the actual setup EXE, ZIP and both signed catalogs."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile


HERE = Path(__file__).resolve().parent
PACKAGE_INFO = "riverswarm-package.json"
PACKAGE_CAT = "riverswarm-package.cat"
DESKTOP = "riverswarm-desktop.exe"
CLI = "riverswarm.exe"
UPDATER = "updater/riverswarm-update.exe"
PAYLOAD = {DESKTOP, CLI, UPDATER, PACKAGE_INFO, PACKAGE_CAT}


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def run(command, *, timeout=90, success=True):
    process = subprocess.run(list(map(str, command)), capture_output=True, timeout=timeout,
                             stdin=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    if success and process.returncode:
        output = (process.stdout + process.stderr).decode(errors="replace")
        raise RuntimeError(f"{Path(command[0]).name} failed ({process.returncode}): {output[-2000:]}")
    return process


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def sdk_tool():
    root = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin"
    candidates = [p for p in root.glob("*/x64/signtool.exe")
                  if re.fullmatch(r"[0-9]+(?:\.[0-9]+){3}", p.parents[1].name)]
    require(bool(candidates), "Install the Windows SDK x64 signing tools to run acceptance")
    return max(candidates, key=lambda p: tuple(map(int, p.parents[1].name.split("."))))


def verify_signed(tool, path):
    from native_signer import check_publisher

    run([tool, "verify", "/q", "/all", "/pa", "/tw", path])
    check_publisher(path)


def catalog_member(directory, target):
    if target.name.endswith("-setup.exe"):
        member = directory / (target.name + ".sha256.bin")
        member.write_bytes(sha256(target).encode("ascii"))
    else:
        member = directory / (target.name + ".bin")
        shutil.copyfile(target, member)
    return member


def verify_binding(tool, catalog, target, scratch):
    verify_signed(tool, catalog)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="catalog-") as folder:
        directory = Path(folder)
        member = catalog_member(directory, target)
        command = [tool, "verify", "/q", "/pa", "/hash", "SHA256", "/c", catalog, member]
        run(command)
        modified = directory / target.name
        shutil.copyfile(target, modified)
        with modified.open("r+b") as stream:
            stream.seek(-1, os.SEEK_END)
            last = stream.read(1)[0]
            stream.seek(-1, os.SEEK_END)
            stream.write(bytes([last ^ 1]))
        catalog_member(directory, modified)
        require(run(command, success=False).returncode != 0,
                f"Catalog accepted altered bytes of {target.name}")


def extract_zip(archive, output):
    # Only ordinary Windows payload paths are valid in a release.
    seen = set()
    with zipfile.ZipFile(archive) as package:
        require(sum(row.file_size for row in package.infolist()) <= 1024**3, "ZIP exceeds 1 GiB")
        for row in package.infolist():
            name = row.filename.removesuffix("/") if row.is_dir() else row.filename
            require(name == "updater" if row.is_dir() else name in PAYLOAD,
                    f"Unexpected ZIP member {name!r}")
            require(name.casefold() not in seen and ((row.external_attr >> 16) & 0o170000) != 0o120000,
                    f"Duplicate ZIP member or symlink: {name!r}")
            seen.add(name.casefold())
            if not row.is_dir():
                package.extract(row, output)


def package_files(root):
    return {p.relative_to(root).as_posix(): p for p in root.rglob("*") if p.is_file()}


def inspect_flavor(root, kind, version, signtool, scratch):
    files = package_files(root)
    require(files.keys() == PAYLOAD,
            f"{kind} package differs from the five-file distribution: {files.keys() ^ PAYLOAD}")
    verify_binding(signtool, files[PACKAGE_CAT], files[PACKAGE_INFO], scratch)
    info = json.loads(files[PACKAGE_INFO].read_text(encoding="utf-8-sig"))
    require((info["product"], info["arch"], info["kind"], info["version"], info["format"])
            == ("RiverSwarm", "x64", kind, version, 1), f"{kind} manifest metadata mismatch")
    entries = {entry["path"]: entry["sha256"] for entry in info["files"]}
    require(len(entries) == len(info["files"]), "Duplicate paths in signed manifest")
    actual = {name: sha256(path) for name, path in files.items()
              if name not in {PACKAGE_INFO, PACKAGE_CAT}}
    require(entries == actual, f"{kind} files differ from the signed inventory")
    for native in (files[CLI], files[DESKTOP], files[UPDATER]):
        verify_signed(signtool, native)
    result = run([files[CLI], "--version"]).stdout.decode().strip()
    require(result == "RiverSwarm " + version, f"Wrong packaged CLI version {result!r}")
    require(info.get("project_id") == 337 and re.fullmatch(r"[0-9a-f]{40}", info.get("source_commit", "")),
            f"{kind} lacks its authenticated build identity")
    return actual, info["source_commit"]


def verify(artifacts, version, scratch):
    from desktop import exercise, manual_check
    from setup_dialog import check_cancel
    from setup_resources import read_setup

    signtool = sdk_tool()
    base = f"RiverSwarm-{version}-windows-x64"
    setup, archive = (artifacts / (base + suffix) for suffix in ("-setup.exe", ".zip"))
    for artifact in (setup, archive):
        verify_binding(signtool, artifact.with_name(artifact.name + ".cat"), artifact, scratch)
    verify_signed(signtool, setup)
    embedded = scratch / "installed-payload.zip"
    read_setup(setup, embedded)
    installed, portable = scratch / "installed", scratch / "portable"
    extract_zip(embedded, installed)
    extract_zip(archive, portable)
    common, source = inspect_flavor(portable, "portable", version, signtool, scratch)
    app_files, installed_source = inspect_flavor(installed, "installed", version, signtool, scratch)
    require(source == installed_source and common == app_files,
            "Setup and portable ZIP disagree on source commit or application bytes")
    installed_files = {name: {"size": file.stat().st_size, "sha256": sha256(file)}
                       for name, file in package_files(installed).items()}
    check_cancel(setup, version, scratch)
    for root, kind in [(installed, "installed"), (portable, "portable")]:
        exercise(root / DESKTOP, version, scratch / ("profile-" + kind))
    # A real manual request is allowed when the user has disabled automatic checks.
    manual_check(portable / DESKTOP, version, scratch / "manual-clean", tampered=False)
    # Change only the disposable extracted CLI. Keep the signed desktop and worker intact.
    with (portable / CLI).open("ab") as file:
        file.write(b"test mutation")
    manual_check(portable / DESKTOP, version, scratch / "manual-tampered", tampered=True)
    return {"version": version, "source_commit": source, "setup_sha256": sha256(setup),
            "setup_size": setup.stat().st_size, "zip_sha256": sha256(archive), "installed": installed_files}


def main():
    if os.name != "nt":
        print("SKIP: signed Windows package acceptance requires Windows")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--receipt", type=Path, help="Write verified identities to a new JSON file")
    args = parser.parse_args()
    require(bool(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", args.version)),
            "Expected a SemVer release version")
    cache = HERE.parents[1] / "target"
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache, prefix="windows-release-") as folder:
        result = verify(args.artifacts.resolve(strict=True), args.version, Path(folder))
    data = json.dumps(result, indent=2, sort_keys=True)
    if args.receipt:
        with args.receipt.open("x", encoding="utf-8", newline="\n") as output:
            output.write(data + "\n")
    print(data)


if __name__ == "__main__":
    main()
