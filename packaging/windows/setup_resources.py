"""Embed the setup ZIP before Authenticode signing, or read it without executing the PE."""

import argparse
import ctypes as ct
from ctypes import wintypes as wt
from contextlib import contextmanager
from pathlib import Path

from tool_errors import run

RCDATA, MANIFEST = (10, 101), (24, 1)
LANG_NEUTRAL = 0
MAX_PAYLOAD = 1024 * 1024 * 1024
MANIFEST_BYTES = Path(__file__).with_name("setup.manifest").read_text(encoding="utf-8").encode("utf-8")
k32 = ct.WinDLL("kernel32", use_last_error=True)
handle = wt.HANDLE
identifier = ct.c_void_p  # MAKEINTRESOURCEW
lang_callback = ct.WINFUNCTYPE(wt.BOOL, handle, identifier, identifier, wt.WORD, ct.c_ssize_t)


def api(name, result, *args):
    function = getattr(k32, name)
    function.argtypes = args
    function.restype = result
    return function


load = api("LoadLibraryExW", handle, wt.LPCWSTR, handle, wt.DWORD)
free = api("FreeLibrary", wt.BOOL, handle)
enumerate_lang = api("EnumResourceLanguagesW", wt.BOOL, handle, identifier, identifier, lang_callback, ct.c_ssize_t)
find = api("FindResourceExW", handle, handle, identifier, identifier, wt.WORD)
size_of = api("SizeofResource", wt.DWORD, handle, handle)
load_data = api("LoadResource", handle, handle, handle)
address = api("LockResource", ct.c_void_p, handle)
begin = api("BeginUpdateResourceW", handle, wt.LPCWSTR, wt.BOOL)
update = api("UpdateResourceW", wt.BOOL, handle, identifier, identifier, wt.WORD, ct.c_void_p, wt.DWORD)
end = api("EndUpdateResourceW", wt.BOOL, handle, wt.BOOL)


def checked(result):
    if not result:
        raise ct.WinError(ct.get_last_error())
    return result


@contextmanager
def data_module(executable):
    # LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE.
    module = checked(load(str(executable.resolve()), None, 0x40 | 0x20))
    try:
        yield module
    finally:
        checked(free(module))


def languages(module, key):
    result = []

    @lang_callback
    def collect(_module, _type, _name, lang, _param):
        result.append(lang)
        return True

    if not enumerate_lang(module, *key, collect, 0):
        error = ct.get_last_error()
        if error not in (1812, 1813, 1814, 1815):
            raise ct.WinError(error)
    return result


def read_resource(module, key, limit):
    if languages(module, key) != [LANG_NEUTRAL]:
        raise ValueError(f"expected a single neutral setup resource {key}")
    info = checked(find(module, *key, LANG_NEUTRAL))
    length = checked(size_of(module, info))
    if length > limit:
        raise ValueError("setup resource exceeds the release limit")
    data = checked(address(checked(load_data(module, info))))
    return ct.string_at(data, length)


def embed(executable, archive):
    with data_module(executable) as module:
        if languages(module, RCDATA):
            raise ValueError("setup stub already contains a payload")
        previous = languages(module, MANIFEST)
    if not 0 < archive.stat().st_size <= MAX_PAYLOAD:
        raise ValueError("unexpected setup payload size")
    payload = archive.read_bytes()
    context = checked(begin(str(executable), False))
    try:
        for lang in previous:
            if lang != LANG_NEUTRAL:
                checked(update(context, *MANIFEST, lang, None, 0))
        for key, contents in ((RCDATA, payload), (MANIFEST, MANIFEST_BYTES)):
            checked(update(context, *key, LANG_NEUTRAL, contents, len(contents)))
    except BaseException:
        checked(end(context, True))
        raise
    checked(end(context, False))


def extract(executable, archive):
    with data_module(executable) as module:
        if read_resource(module, MANIFEST, 64 * 1024) != MANIFEST_BYTES:
            raise ValueError("setup execution manifest differs from the approved build manifest")
        payload = read_resource(module, RCDATA, MAX_PAYLOAD)
    with archive.open("xb") as dest:
        dest.write(payload)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("embed", "extract"))
    parser.add_argument("setup", type=Path)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    run(embed if args.operation == "embed" else extract, args.setup, args.archive)
