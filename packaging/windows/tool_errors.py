"""Propagate storage exhaustion from packaging helpers to their PowerShell caller."""

import errno
import sys
import zipfile


def run(operation, *args):
    try:
        operation(*args)
    except (OSError, ValueError, zipfile.BadZipFile) as exc:
        print(f"Packaging failed: {exc}", file=sys.stderr)
        if getattr(exc, "errno", None) in (errno.ENOSPC, getattr(errno, "EDQUOT", -1)) or getattr(
                exc, "winerror", None) in (39, 112, 1816):
            sys.exit(28)
        sys.exit(1)
