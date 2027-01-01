"""Observe desktop session sharing and interrupted setup on an unswitched test desktop."""

import argparse
from contextlib import contextmanager
import ctypes as ct
from ctypes import wintypes as wt
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import time

LOCK = ".riverswarm-session.lock"
INTENT = Path(".riverswarm-setup") / "intent.json"
FIXTURE = b'{"test":"interrupted-setup"}'
GENERIC_READ = 0x80000000
GENERIC_WRITE = 0x40000000
SHARE_READ = 1
SHARE_WRITE = 2


@contextmanager
def session_handle(lock, access, sharing):
    import native_desktop as ui

    create = ui.bind(ui._KERNEL, "CreateFileW", wt.HANDLE, wt.LPCWSTR, wt.DWORD,
                     wt.DWORD, ct.c_void_p, wt.DWORD, wt.DWORD, wt.HANDLE)
    handle = create(str(lock), access, sharing, None, 3, 0x80, None)  # OPEN_EXISTING
    if handle == ct.c_void_p(-1).value:
        raise ct.WinError(ct.get_last_error())
    try:
        yield
    finally:
        ui.checked(ui.close(handle))


def assert_sharing_violation(lock, access, sharing):
    try:
        with session_handle(lock, access, sharing):
            pass
    except OSError as error:
        if error.winerror != 32:  # ERROR_SHARING_VIOLATION
            raise
    else:
        raise AssertionError("Desktop allowed a conflicting maintenance handle")


def assert_quick_exit(app, expected):
    import native_desktop as ui

    if ui.wait(app.process.process, 5000) != 0:
        raise AssertionError("Desktop still holds its executable after five seconds")
    get_exit = ui.bind(ui._KERNEL, "GetExitCodeProcess", wt.BOOL, wt.HANDLE, ct.POINTER(wt.DWORD))
    code = wt.DWORD()
    ui.checked(get_exit(app.process.process, ct.byref(code)))
    if code.value != expected:
        raise AssertionError(f"Desktop exited with {code.value}, expected {expected}")
    app.assert_no_worker()


def error_dialog(app, expected):
    import native_desktop as ui

    for window in ui.windows(ui.enum_desktop, app.desktop):
        pid = wt.DWORD()
        ui.get_pid(window, ct.byref(pid))
        if pid.value != app.process.pid:
            continue
        kind = ui.window_class(window)
        if kind == "RiverSwarmDesktop":
            raise AssertionError("Desktop opened despite an installation error")
        if kind == "#32770":
            labels = [ui.label(item) for item in ui.windows(ui.enum_children, window)]
            if any(expected in label for label in labels):
                return window
    return None


def check_error(executable, profile, expected):
    import native_desktop as ui

    with ui.private_app(executable, profile) as app:
        hwnd = ui.until(lambda: error_dialog(app, expected), seconds=5)
        buttons = [x for x in ui.windows(ui.enum_children, hwnd)
                   if ui.window_class(x).casefold() == "button"]
        if len(buttons) != 1:
            raise AssertionError("Expected one acknowledgement button in the startup error dialog")
        ui.message(buttons[0], 0x00F5)  # BM_CLICK
        assert_quick_exit(app, 1)


def check_shared_lock(executable, profile):
    import native_desktop as ui

    lock = executable.parent / LOCK
    assert not lock.exists()
    with ui.private_app(executable, profile) as owner:
        original = ui.until(owner.window)
        assert lock.is_file(), "Portable first launch did not create a session lock"
        with session_handle(lock, GENERIC_READ, SHARE_READ):
            assert_sharing_violation(lock, GENERIC_READ, 0)
            assert_sharing_violation(lock, GENERIC_WRITE, SHARE_READ | SHARE_WRITE)
        with ui.private_app(executable, profile) as duplicate:
            assert_quick_exit(duplicate, 0)
        owner.close_normally(original)
    lock.chmod(stat.S_IREAD)
    try:
        with session_handle(lock, GENERIC_READ, SHARE_READ), ui.private_app(executable, profile) as app:
            app.close_normally(ui.until(app.window))
            assert_quick_exit(app, 0)
    finally:
        lock.chmod(stat.S_IREAD | stat.S_IWRITE)


def hold_setup(root):
    intent = root / INTENT
    with session_handle(root / LOCK, GENERIC_READ | GENERIC_WRITE, 0):
        intent.parent.mkdir()
        intent.write_bytes(FIXTURE)
        # The observer kills this process with the handle still open. Bound its lifetime
        # independently in case it is started outside the observer's kill-on-close job.
        time.sleep(30)
        raise AssertionError("The setup crash observer did not terminate this helper")


def check_interrupted_setup(executable, profile):
    import native_desktop as ui

    root = executable.parent
    intent = root / INTENT
    args = ("-B", str(Path(__file__).resolve()), "--hold-setup", str(root))
    with ui.private_app(Path(sys.executable).resolve(), profile, args) as maintenance:
        ui.until(lambda: intent.is_file() and intent.read_bytes() == FIXTURE, seconds=8)
        with ui.private_app(executable, profile) as contender:
            assert_quick_exit(contender, 0)
            moved = executable.with_suffix(".moved")
            executable.rename(moved)
            moved.rename(executable)
        ui.checked(ui.terminate_job(maintenance.job, 37))
        ui.until(lambda: ui.processes(maintenance.job).active == 0, seconds=5)
    check_error(executable, profile, "run RiverSwarm Setup again")
    assert intent.read_bytes() == FIXTURE, "Desktop changed setup's recovery state"
    intent.unlink()
    with ui.private_app(executable, profile) as app:
        app.close_normally(ui.until(app.window))
        assert_quick_exit(app, 0)


def main():
    if os.name != "nt":
        raise SystemExit("The startup observer requires Windows")
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--application", type=Path)
    mode.add_argument("--hold-setup", type=Path)
    args = parser.parse_args()
    if args.hold_setup:
        hold_setup(args.hold_setup)
        return
    target = Path(__file__).resolve().parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="session-startup-") as directory:
        root = Path(directory)
        executable = root / "riverswarm-desktop.exe"
        shutil.copyfile(args.application.resolve(strict=True), executable)
        profile = root / "profile"
        settings = profile / "localappdata" / "RiverSwarm" / "updates.json"
        settings.parent.mkdir(parents=True)
        settings.write_text('{"automatic":false,"minutes":1440}', encoding="utf8")
        check_shared_lock(executable, profile)
        check_interrupted_setup(executable, profile)
        (root / LOCK).unlink()
        (root / LOCK).mkdir()
        check_error(executable, profile, "Cannot open this RiverSwarm installation.")


if __name__ == "__main__":
    main()
