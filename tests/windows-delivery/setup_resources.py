"""Inspect a Windows Setup PE and copy its embedded ZIP without executing the image."""

import ctypes as ct
from ctypes import wintypes as wt
import struct
from xml.etree import ElementTree


def api(name, result, *args):
    func = getattr(KERNEL, name)
    func.restype = result
    func.argtypes = args
    return func


KERNEL = ct.WinDLL("kernel32", use_last_error=True)
H = wt.HANDLE
P = ct.c_void_p
LANG_CALLBACK = ct.WINFUNCTYPE(wt.BOOL, H, P, P, wt.WORD, wt.LPARAM)
load_datafile = api("LoadLibraryExW", H, wt.LPCWSTR, H, wt.DWORD)
free_library = api("FreeLibrary", wt.BOOL, H)
languages = api("EnumResourceLanguagesW", wt.BOOL, H, P, P, LANG_CALLBACK, wt.LPARAM)
find = api("FindResourceExW", H, H, P, P, wt.WORD)
resource_size = api("SizeofResource", wt.DWORD, H, H)
load_resource = api("LoadResource", H, H, H)
lock_resource = api("LockResource", P, H)


def checked(value):
    if not value:
        raise ct.WinError(ct.get_last_error())
    return value


def inspect_pe(file):
    with file.open("rb") as stream:
        header = stream.read(64)
        if len(header) != 64 or header[:2] != b"MZ":
            raise ValueError("Setup lacks a DOS header")
        stream.seek(struct.unpack_from("<I", header, 60)[0])
        header = stream.read(96)
    if len(header) != 96 or header[:4] != b"PE\0\0":
        raise ValueError("Setup lacks a PE header")
    machine = struct.unpack_from("<H", header, 4)[0]
    size, flags, magic = struct.unpack_from("<HHH", header, 20)
    subsystem = struct.unpack_from("<H", header, 24 + 68)[0]
    if (machine != 0x8664 or magic != 0x20B or size < 112 or subsystem != 2
            or not flags & 0x0002 or flags & 0x2000):
        raise ValueError("Setup must be an AMD64 PE32+ GUI executable")


def resource(module, kind, identity, limit):
    entries = []

    @LANG_CALLBACK
    def collect(_module, _kind, _id, language, _parameter):
        entries.append(language)
        return True

    checked(languages(module, kind, identity, collect, 0))
    if entries != [0]:
        raise ValueError(f"Resource #{kind}/#{identity} must have one language-neutral entry")
    entry = checked(find(module, kind, identity, 0))
    size = checked(resource_size(module, entry))
    if size > limit:
        raise ValueError(f"Resource #{kind}/#{identity} exceeds its size limit")
    address = checked(lock_resource(checked(load_resource(module, entry))))
    return address, size


def check_manifest(data):
    ns = {"asm": "urn:schemas-microsoft-com:asm.v1", "trust": "urn:schemas-microsoft-com:asm.v3"}
    root = ElementTree.fromstring(data)
    if root.tag != f"{{{ns['asm']}}}assembly":
        raise ValueError("Setup's activation manifest has an unexpected root")
    level_path = "trust:trustInfo/trust:security/trust:requestedPrivileges/trust:requestedExecutionLevel"
    levels = root.findall(level_path, ns)
    if len(levels) != 1 or levels[0].get("level") != "asInvoker" or levels[0].get("uiAccess") != "false":
        raise ValueError("Opening Setup must use the launching user's token")
    dep_path = "asm:dependency/asm:dependentAssembly/asm:assemblyIdentity"
    controls = [node for node in root.findall(dep_path, ns)
                if node.get("name", "").lower() == "microsoft.windows.common-controls"]
    expected = {"type": "win32", "version": "6.0.0.0", "processorArchitecture": "amd64",
                "publicKeyToken": "6595b64144ccf1df"}
    if len(controls) != 1 or any(controls[0].get(k, "").lower() != v for k, v in expected.items()):
        raise ValueError("Setup lacks the native AMD64 common-controls v6 dependency")


def read_setup(setup, output_zip):
    inspect_pe(setup)
    # DATAFILE_EXCLUSIVE | IMAGE_RESOURCE maps data only; the PE entry point never runs.
    module = checked(load_datafile(str(setup), None, 0x40 | 0x20))
    try:
        manifest, length = resource(module, 24, 1, 64 * 1024)
        check_manifest(ct.string_at(manifest, length))
        payload, length = resource(module, 10, 101, 1024**3)
        with output_zip.open("xb") as destination:
            for offset in range(0, length, 1024 * 1024):
                destination.write(ct.string_at(payload + offset, min(length - offset, 1024 * 1024)))
    finally:
        checked(free_library(module))
