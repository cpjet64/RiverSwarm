"""Verify a RiverSwarm Windows release using the actual MSI, ZIP and both signed catalogs."""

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


def verify_binding(tool, catalog, target, scratch):
    verify_signed(tool, catalog)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="catalog-") as folder:
        member = Path(folder) / (target.name + ".bin")
        shutil.copyfile(target, member)
        command = [tool, "verify", "/q", "/pa", "/hash", "SHA256", "/c", catalog, member]
        run(command)
        with member.open("ab") as file:
            file.write(b"modified")
        require(run(command, success=False).returncode != 0,
                f"Catalog accepted altered bytes of {target.name}")


def extract_zip(archive, output):
    # Only ordinary Windows payload paths are valid in a release.
    seen = set()
    with zipfile.ZipFile(archive) as package:
        require(sum(row.file_size for row in package.infolist()) <= 1024**3, "ZIP exceeds 1 GiB")
        for row in package.infolist():
            name = row.filename.removesuffix("/") if row.is_dir() else row.filename
            require(all(re.fullmatch(r"[A-Za-z0-9_+-][A-Za-z0-9_.+-]*", part)
                        and not part.endswith(".")
                        and not re.fullmatch(r"(?:CON|NUL|AUX|PRN|COM[0-9]|LPT[0-9])(?:\..*)?",
                                             part, re.IGNORECASE)
                        for part in name.split("/")),
                    f"Invalid ZIP member {name!r}")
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
    return actual


def inspect_msi(msi, expected, guard=None):
    from native_msi import inspect_database

    details = inspect_database(msi, guard)
    props = details["properties"]
    require(details["platform"].split(";")[0].lower() == "x64", "Expected x64 MSI metadata")
    require(props["ProductName"] == "RiverSwarm" and props["Manufacturer"] == "RiverSwarm",
            "Unexpected Windows Installer product")
    require(props["UpgradeCode"].upper() == "{A4316532-59F4-4740-90EA-B1EE4DB5C493}",
            "MSI UpgradeCode changed")
    require(props["RIVERSWARM_RELEASE_VERSION"] == expected, "MSI lacks the exact release SemVer")
    desktop = [entry for entry in details["files"] if entry["FileName"].split("|")[-1] == DESKTOP]
    require(len(desktop) == 1, "MSI did not declare exactly one desktop executable")
    match = desktop[0]
    require(any(DESKTOP in row["Target"].lower() or f"[#{match['File']}]" in row["Target"]
                or row["Component_"] == match["Component_"] for row in details["shortcuts"]),
            "MSI lacks an entry point for the desktop application")


def extract_msi(msi, image):
    image.mkdir()
    # Administrative installation expands the package into TARGETDIR without registering the product.
    msiexec = Path(os.environ["SystemRoot"]) / "System32/msiexec.exe"
    run([msiexec, "/a", msi, "/qn", "/norestart", f"TARGETDIR={image}"], timeout=150)
    executables = list(image.rglob(DESKTOP))
    require(len(executables) == 1, "MSI administrative image lacks a unique desktop executable")
    return executables[0].parent


def verify(artifacts, version, scratch):
    from desktop import exercise, manual_check

    signtool = sdk_tool()
    base = f"RiverSwarm-{version}-windows-x64"
    msi, archive = (artifacts / (base + suffix) for suffix in (".msi", ".zip"))
    for artifact in (msi, archive):
        verify_binding(signtool, artifact.with_name(artifact.name + ".cat"), artifact, scratch)
    verify_signed(signtool, msi)
    guard = scratch / "ReleaseGuard.exe"
    inspect_msi(msi, version, guard)
    verify_signed(signtool, guard)
    installed = extract_msi(msi, scratch / "image")
    portable = scratch / "portable"
    extract_zip(archive, portable)
    portable_inventory = inspect_flavor(portable, "portable", version, signtool, scratch)
    installed_inventory = inspect_flavor(installed, "installed", version, signtool, scratch)
    require(portable_inventory == installed_inventory, "MSI and ZIP install different application bytes")
    for root, kind in [(installed, "installed"), (portable, "portable")]:
        exercise(root / DESKTOP, version, scratch / ("profile-" + kind))
    # A real manual request is allowed when the user has disabled automatic checks.
    manual_check(portable / DESKTOP, version, scratch / "manual-clean", tampered=False)
    # Change only the disposable extracted CLI. Keep the signed desktop and worker intact.
    with (portable / CLI).open("ab") as file:
        file.write(b"test mutation")
    manual_check(portable / DESKTOP, version, scratch / "manual-tampered", tampered=True)
    print(json.dumps({"version": version, "msi_sha256": sha256(msi), "zip_sha256": sha256(archive),
                      "verified_payload_files": len(portable_inventory)}, indent=2))


def main():
    if os.name != "nt":
        print("SKIP: signed Windows package acceptance requires Windows")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    require(bool(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", args.version)),
            "Expected a SemVer release version")
    cache = HERE.parents[1] / "target"
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache, prefix="windows-release-") as folder:
        verify(args.artifacts.resolve(strict=True), args.version, Path(folder))


if __name__ == "__main__":
    main()
