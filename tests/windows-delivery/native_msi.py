"""Read-only Windows Installer database access for the packaged-release acceptance test."""

import ctypes as ct
from ctypes import wintypes as wt
from contextlib import contextmanager


def api(name, *types):
    proc = getattr(MSI, name)
    proc.restype = wt.UINT
    proc.argtypes = types
    return proc


MSI = ct.WinDLL("msi")
H = wt.UINT
HP = ct.POINTER(H)
UINT = wt.UINT
DWORD = wt.DWORD
DWORDP = ct.POINTER(DWORD)
open_db = api("MsiOpenDatabaseW", wt.LPCWSTR, wt.LPCWSTR, HP)
open_view = api("MsiDatabaseOpenViewW", H, wt.LPCWSTR, HP)
execute = api("MsiViewExecute", H, H)
fetch = api("MsiViewFetch", H, HP)
close = api("MsiCloseHandle", H)
get_text = api("MsiRecordGetStringW", H, UINT, wt.LPWSTR, DWORDP)
get_size = api("MsiRecordDataSize", H, UINT)
get_bytes = api("MsiRecordReadStream", H, UINT, ct.c_void_p, DWORDP)
get_summary = api("MsiGetSummaryInformationW", H, wt.LPCWSTR, UINT, HP)
summary_value = api("MsiSummaryInfoGetPropertyW", H, UINT, HP, ct.POINTER(ct.c_int),
                    ct.POINTER(wt.FILETIME), wt.LPWSTR, DWORDP)


def checked(status):
    if status:
        raise ct.WinError(status)


@contextmanager
def handle(open_function, *args):
    identifier = H()
    checked(open_function(*args, ct.byref(identifier)))
    try:
        yield identifier
    finally:
        checked(close(identifier))


def text_field(record, index):
    buffer = ct.create_unicode_buffer(32768)
    length = DWORD(len(buffer))
    checked(get_text(record, index, buffer, ct.byref(length)))
    return buffer.value


def record_fields(record, names):
    result = {}
    for index, name in enumerate(names, 1):
        if name != "Data":
            result[name] = text_field(record, index)
            continue
        length = DWORD(get_size(record, index))
        if not 2 <= length.value <= 32 * 1024 * 1024:
            raise ValueError("Invalid embedded Windows Installer guard size")
        buffer = ct.create_string_buffer(length.value)
        checked(get_bytes(record, index, buffer, ct.byref(length)))
        if length.value != len(buffer) or not buffer.raw.startswith(b"MZ"):
            raise ValueError("The Windows Installer guard stream is not a complete PE file")
        result[name] = buffer.raw
    return result


def table(db, tablename, *names):
    # Identifiers come only from the constant queries below.
    columns = ", ".join(f"`{key}`" for key in names)
    query = f"SELECT {columns} FROM `{tablename}`"
    rows = []
    with handle(open_view, db, query) as view:
        checked(execute(view, 0))
        while True:
            row = H()
            status = fetch(view, ct.byref(row))
            if status == 259:  # ERROR_NO_MORE_ITEMS
                return rows
            checked(status)
            try:
                rows.append(record_fields(row, names))
            finally:
                checked(close(row))


def platform(db):
    with handle(get_summary, db, None, 0) as summary:
        size = DWORD(1024)
        buffer = ct.create_unicode_buffer(size.value)
        kind = UINT()
        integer = ct.c_int()
        stamp = wt.FILETIME()
        checked(summary_value(summary, 7, ct.byref(kind), ct.byref(integer),
                              ct.byref(stamp), buffer, ct.byref(size)))
        return buffer.value


def inspect_database(path, guard):
    with handle(open_db, str(path), None) as db:  # MSIDBOPEN_READONLY
        tables = {item["Name"] for item in table(db, "_Tables", "Name")}
        custom = {row["Action"] for row in table(db, "CustomAction", "Action")} if "CustomAction" in tables else set()
        admin = {row["Action"] for row in table(db, "AdminExecuteSequence", "Action")}
        if custom & admin:
            raise ValueError("Administrative extraction would run a custom action")
        if guard is not None:
            binaries = table(db, "Binary", "Name", "Data")
            if len(binaries) != 1 or binaries[0]["Name"] != "ReleaseGuard":
                raise ValueError("Unexpected Windows Installer embedded action payload")
            with guard.open("xb") as file:
                file.write(binaries[0]["Data"])
        return {
            "platform": platform(db),
            "properties": {row["Property"]: row["Value"] for row in table(db, "Property", "Property", "Value")},
            "shortcuts": table(db, "Shortcut", "Name", "Target", "Component_"),
            "files": table(db, "File", "File", "FileName", "Component_"),
        }
