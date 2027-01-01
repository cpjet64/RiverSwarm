import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if os.name != "nt":
    raise unittest.SkipTest("Windows catalog diagnostic")

HERE = Path(__file__).resolve().parents[1]
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
from capture_catalog import CATALOG_CTL, LIMIT, SIGNED_DATA, capture, catalog, recognized


def field(tag, value):
    length = len(value)
    count = max(1, (length.bit_length() + 7) // 8)
    size = bytes([length]) if length < 128 else bytes([128 + count]) + length.to_bytes(count, "big")
    return bytes([tag]) + size + value


def signed_shape(ctl, publisher, *, oid=CATALOG_CTL):
    # Deliberately invalid signature bytes test quarantine framing only.
    info = b"".join((field(2, b"\x01"), field(0x30, b""), field(0x30, b""), field(0xa0, b""),
                     field(0x30, b""), field(4, b"invalid signature")))
    inner = (field(2, b"\x01") + field(0x31, b"") + field(0x30, field(6, oid) + field(0xa0, ctl))
             + field(0xa0, publisher) + field(0x31, field(0x30, info)))
    return field(0x30, field(6, SIGNED_DATA) + field(0xa0, field(0x30, inner)))


class CatalogProbeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        parent = REPO / ".ci-cache"
        parent.mkdir(exist_ok=True)
        cls.work = tempfile.TemporaryDirectory(dir=parent, prefix="catalog-test-")
        cls.addClassCleanup(cls.work.cleanup)
        cls.root = Path(cls.work.name)
        members = cls.root / "member"
        members.mkdir()
        (members / "probe.json.bin").write_bytes(b'{"fixture":1}\n')
        source = cls.root / "unsigned.cat"
        # Use the installed PowerShell under its normal configured policy.
        cls.shell = Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe"
        if not cls.shell.is_file():
            cls.shell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        script = ("$ErrorActionPreference='Stop'; $null=New-FileCatalog -CatalogVersion 2.0 "
                  "-Path $env:CATALOG_MEMBERS -CatalogFilePath $env:CATALOG_OUTPUT")
        result = subprocess.run([str(cls.shell), "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script],
                                env={**os.environ, "CATALOG_MEMBERS": str(members), "CATALOG_OUTPUT": str(source)},
                                capture_output=True, timeout=25, creationflags=subprocess.CREATE_NO_WINDOW)
        if result.returncode:
            raise AssertionError("Native Windows v2 catalog creation failed")
        cls.original = source.read_bytes()
        cls.ctl, _ = catalog(cls.original, False)
        cls.publisher = (REPO / "ci/signing/certs/publisher.der").read_bytes()

    def fixture(self, base):
        fixed = base / ".ci-cache/catalog-diagnostic"
        fixed.mkdir(parents=True)
        (fixed / "release.cat").write_bytes(self.original)
        path = fixed / (".sign-" + "a" * 32 + ".cat")
        output = signed_shape(self.ctl, self.publisher)
        path.write_bytes(output)
        cert = base / "ci/signing/certs/publisher.der"
        cert.parent.mkdir(parents=True)
        cert.write_bytes(self.publisher)
        ci = {"GITLAB_CI": "true", "CI_PROJECT_ID": "337", "CI_PROJECT_PATH": "cpjet64/riverswarm",
              "CI_RUNNER_ID": "15", "CI_COMMIT_REF_PROTECTED": "true", "CI_PIPELINE_SOURCE": "push",
              "CI_COMMIT_BRANCH": "main", "CI_COMMIT_REF_NAME": "main", "CI_JOB_MANUAL": "true",
              "CI_JOB_NAME": "windows-catalog-diagnostic", "CI_COMMIT_SHA": "a" * 40, "CI_PROJECT_DIR": str(base),
              "CI_PROJECT_VISIBILITY": "private"}
        return ci, path, output

    def test_exact_received_bytes_only(self):
        with tempfile.TemporaryDirectory(dir=self.root) as workspace:
            base = Path(workspace)
            env, path, output = self.fixture(base)
            with patch.dict(os.environ, env, clear=True):
                capture(base, path, "audit-" + "b" * 32, hashlib.sha256(self.original).hexdigest())
            files = list(p.relative_to(base).as_posix() for p in (base / "dist").rglob("*") if p.is_file())
            self.assertEqual(files, ["dist/catalog-diagnostics/returned.cat"])
            self.assertEqual((base / files[0]).read_bytes(), output)

    def test_changed_wrong_format_unbound_oversized_or_trailing_bytes_refused(self):
        shapes = (signed_shape(self.ctl, field(0x30, b"wrong")), signed_shape(self.ctl, self.publisher, oid=b"x"),
                  signed_shape(field(0x30, b"changed content"), self.publisher), self.original, b"<html>",
                  b"x" * (LIMIT + 1), signed_shape(self.ctl, self.publisher) + b"extra")
        for response in shapes:
            with self.assertRaises(ValueError):
                recognized(self.original, response, self.publisher)

    def test_job_token_or_caller_paths_cannot_select_other_artifacts(self):
        with tempfile.TemporaryDirectory(dir=self.root) as workspace:
            base = Path(workspace)
            env, path, _ = self.fixture(base)
            for key, value in (("CI_RUNNER_ID", "16"), ("CI_COMMIT_BRANCH", "feature"),
                               ("CI_JOB_NAME", "windows-release-candidate"), ("CI_JOB_MANUAL", "false")):
                with patch.dict(os.environ, dict(env, **{key: value}), clear=True), self.assertRaises(ValueError):
                    capture(base, path, "audit-" + "b" * 32, hashlib.sha256(self.original).hexdigest())
            with patch.dict(os.environ, env, clear=True):
                for p, digest in ((path, "0" * 64), (path.with_name("another.cat"), "0" * 64)):
                    with self.assertRaises(ValueError):
                        capture(base, p, "audit-" + "b" * 32, digest)
            self.assertFalse((base / "dist").exists())

    def test_probe_sends_only_the_fixed_native_catalog_to_a_stub_signer(self):
        with tempfile.TemporaryDirectory(dir=self.root) as workspace:
            base = Path(workspace)
            native = base / "ci/diagnostics/probe.ps1"
            signer = base / "ci/signing/sign-file.ps1"
            native.parent.mkdir(parents=True)
            signer.parent.mkdir(parents=True)
            shutil.copyfile(HERE / "probe.ps1", native)
            shutil.copyfile(REPO / "ci/signing/common.ps1", signer.with_name("common.ps1"))
            signer.write_text("param([string]$Path,[switch]$CaptureRejectedCatalog)\n"
                              "if (!$CaptureRejectedCatalog -or (Split-Path $Path -Leaf) -ne 'release.cat') {exit 3}\n"
                              "Write-Host 'OFFLINE_FIXED_CAT_SIGN_REQUEST'\nexit 19\n", encoding="ascii")
            # Only native tool paths and the public CI metadata reach this fixture.
            env = {key: os.environ[key] for key in
                   ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "OS", "PATHEXT", "TEMP", "TMP",
                    "USERPROFILE", "ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA") if key in os.environ}
            env.update({"GITLAB_CI": "true", "CI_PROJECT_ID": "337", "CI_PROJECT_PATH": "cpjet64/riverswarm",
                        "CI_RUNNER_ID": "15", "CI_COMMIT_REF_PROTECTED": "true", "CI_PIPELINE_SOURCE": "push",
                        "CI_JOB_NAME": "windows-catalog-diagnostic", "CI_JOB_MANUAL": "true", "CI_COMMIT_BRANCH": "main",
                        "CI_PROJECT_DIR": str(base), "CI_COMMIT_REF_NAME": "main", "CI_PROJECT_VISIBILITY": "private"})
            env["CI_COMMIT_SHA"] = subprocess.check_output(["git", "-C", str(REPO), "rev-parse", "HEAD"], env=env,
                                                           creationflags=subprocess.CREATE_NO_WINDOW).decode().strip()
            process = subprocess.run([str(self.shell), "-NoLogo", "-NoProfile", "-NonInteractive", "-File", str(native)],
                                     env=env, capture_output=True, timeout=30, creationflags=subprocess.CREATE_NO_WINDOW)
            self.assertNotEqual(process.returncode, 0)
            self.assertIn(b"OFFLINE_FIXED_CAT_SIGN_REQUEST", process.stdout)
            self.assertFalse((base / "dist").exists())
