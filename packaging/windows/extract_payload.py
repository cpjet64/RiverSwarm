"""Extract only the five release files into a new, private directory."""

import shutil
import stat
import struct
import sys
import zipfile
from pathlib import Path

from tool_errors import run

MIB = 1024 * 1024
LIMITS = {
    "riverswarm.exe": 1024 * MIB,
    "riverswarm-desktop.exe": 1024 * MIB,
    "updater/riverswarm-update.exe": 1024 * MIB,
    "riverswarm-package.json": MIB,
    "riverswarm-package.cat": 4 * MIB,
}


def check_directory(stream):
    # Bound the ZIP parser's central-directory allocation before opening it.
    size = stream.seek(0, 2)
    if not 22 <= size < 2**31:
        raise ValueError("invalid release ZIP length")
    stream.seek(-22, 2)
    sig, disk, central_disk, local_count, count, length, pos, comment = struct.unpack(
        "<4s4H2IH", stream.read(22)
    )
    if (sig != b"PK\x05\x06" or disk or central_disk or comment or local_count != count
            or count != len(LIMITS) or length > 128 * 1024 or pos + length != size - 22):
        raise ValueError("invalid release ZIP central directory")


def extract(archive, destination):
    with archive.open("rb") as source:
        check_directory(source)
        with zipfile.ZipFile(source) as package:
            entries = package.infolist()
            if len(entries) != len(LIMITS) or {e.orig_filename for e in entries} != set(LIMITS):
                raise ValueError("unexpected or duplicate release ZIP entry")
            if sum(e.file_size for e in entries) >= 2**31:
                raise ValueError("oversized release ZIP")
            for entry in entries:
                mode = stat.S_IFMT(entry.external_attr >> 16)
                if (not 0 < entry.file_size <= LIMITS[entry.filename]
                        or mode not in (0, stat.S_IFREG) or entry.flag_bits & 1
                        or entry.external_attr & (0x10 | 0x400)
                        or entry.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)):
                    raise ValueError("invalid release ZIP entry metadata")
            destination.mkdir()
            (destination / "updater").mkdir()
            for entry in entries:
                with package.open(entry) as reader, (destination / entry.filename).open("xb") as writer:
                    shutil.copyfileobj(reader, writer, MIB)
                    if writer.tell() != entry.file_size:
                        raise ValueError("release ZIP file length mismatch")


if __name__ == "__main__":
    run(extract, Path(sys.argv[1]), Path(sys.argv[2]))
