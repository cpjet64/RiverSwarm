"""Windows-only checks for the passive Setup image inspector."""

import ctypes as ct
from ctypes import wintypes as wt
import os
from pathlib import Path
import platform
import shutil
import sys
import tempfile
import unittest


MANIFEST = b"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls"
    version="6.0.0.0" processorArchitecture="amd64" publicKeyToken="6595b64144ccf1df"/>
  </dependentAssembly></dependency>
</assembly>"""


def image_with_resources(output, manifest=MANIFEST, language=0, include_zip=True):
    from setup_resources import api, checked

    shutil.copyfile(Path(sys.executable).with_name("pythonw.exe"), output)
    begin = api("BeginUpdateResourceW", wt.HANDLE, wt.LPCWSTR, wt.BOOL)
    put = api("UpdateResourceW", wt.BOOL, wt.HANDLE, ct.c_void_p, ct.c_void_p, wt.WORD,
              ct.c_void_p, wt.DWORD)
    end = api("EndUpdateResourceW", wt.BOOL, wt.HANDLE, wt.BOOL)
    handle = checked(begin(str(output), True))
    discard = True
    try:
        checked(put(handle, 24, 1, 0, manifest, len(manifest)))
        payload = b"PK\x03\x04\x00binary fixture with nulls\x00"
        if include_zip:
            checked(put(handle, 10, 101, language, payload, len(payload)))
        discard = False
    finally:
        checked(end(handle, discard))
    return payload


@unittest.skipUnless(os.name == "nt" and sys.maxsize > 2**32 and platform.machine().lower() in {"amd64", "x86_64"},
                     "requires native Windows x64")
class SetupResources(unittest.TestCase):
    def setUp(self):
        root = Path(__file__).resolve().parents[2] / "target"
        root.mkdir(exist_ok=True)
        location = tempfile.TemporaryDirectory(dir=root, prefix="setup-resource-")
        self.addCleanup(location.cleanup)
        self.image = Path(location.name) / "fixture.exe"
        self.payload = self.image.with_suffix(".zip")

    def test_copies_exact_binary_resource_without_executing(self):
        from setup_resources import read_setup

        expected = image_with_resources(self.image)
        read_setup(self.image, self.payload)
        self.assertEqual(expected, self.payload.read_bytes())

    def test_manifest_requires_unelevated_entry_and_native_controls(self):
        from setup_resources import check_manifest

        for old, new in ((b"asInvoker", b"requireAdministrator"), (b'uiAccess="false"', b'uiAccess="true"'),
                         (b"6.0.0.0", b"5.0.0.0"), (b"amd64", b"x86")):
            with self.subTest(value=new), self.assertRaises(ValueError):
                check_manifest(MANIFEST.replace(old, new))

    def test_rejects_non_neutral_payload(self):
        from setup_resources import read_setup

        image_with_resources(self.image, language=1033)
        with self.assertRaises(ValueError):
            read_setup(self.image, self.payload)
        self.assertFalse(self.payload.exists())

    def test_rejects_missing_payload(self):
        from setup_resources import read_setup

        image_with_resources(self.image, include_zip=False)
        with self.assertRaises(OSError):
            read_setup(self.image, self.payload)
        self.assertFalse(self.payload.exists())


if __name__ == "__main__":
    unittest.main()
