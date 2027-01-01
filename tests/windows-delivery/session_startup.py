"""Observe exact RiverSwarm startup outcomes on an unswitched test desktop."""

import argparse
import ctypes as ct
from ctypes import wintypes as wt
from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import tempfile


@contextmanager
def exclusive_session(lock):
    import native_desktop as ui
    create = ui.bind(ui._KERNEL, "CreateFileW", wt.HANDLE, wt.LPCWSTR, wt.DWORD,
                     wt.DWORD, ct.c_void_p, wt.DWORD, wt.DWORD, wt.HANDLE)
    handle = create(str(lock), 0xC0000000, 0, None, 4, 0x80, None)
    if handle == ct.c_void_p(-1).value:
        raise ct.WinError(ct.get_last_error())
    try:
        yield
    finally:
        ui.checked(ui.close(handle))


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


def error_dialog(app):
    import native_desktop as ui
    for window in ui.windows(ui.enum_desktop, app.desktop):
        pid = wt.DWORD()
        ui.get_pid(window, ct.byref(pid))
        if pid.value == app.process.pid and ui.window_class(window) == "#32770":
            labels = [ui.label(item) for item in ui.windows(ui.enum_children, window)]
            if any("Cannot open this RiverSwarm installation." in label for label in labels):
                return window
    return None


def check_application(source, scratch, profile):
    import native_desktop as ui
    executable = scratch / "riverswarm-desktop.exe"
    shutil.copyfile(source, executable)
    lock = scratch / ".riverswarm-session.lock"
    with exclusive_session(lock), ui.private_app(executable, profile) as app:
        assert_quick_exit(app, 0)
        moved = executable.with_suffix(".moved")
        executable.rename(moved)
        moved.rename(executable)
    with ui.private_app(executable, profile) as owner:
        original = ui.until(owner.window)
        with ui.private_app(executable, profile) as duplicate:
            assert_quick_exit(duplicate, 0)
        owner.close_normally(original)
    lock.unlink()
    # A directory at the required lock-file path is a genuine filesystem error.
    lock.mkdir()
    with ui.private_app(executable, profile) as app:
        hwnd = ui.until(lambda: error_dialog(app), seconds=5)
        buttons = [x for x in ui.windows(ui.enum_children, hwnd) if ui.window_class(x).casefold() == "button"]
        if len(buttons) != 1:
            raise AssertionError("Expected one acknowledgement button in the startup error dialog")
        ui.message(buttons[0], 0x00F5)  # BM_CLICK
        assert_quick_exit(app, 1)


def check_registry_fixture(source, scratch, profile):
    import native_desktop as ui
    exe = scratch / "riverswarm-private-hive-test.exe"
    shutil.copyfile(source, exe)
    name = "startup_tests::maintenance_marker_allows_the_desktop_to_exit_without_interaction"
    with ui.private_app(exe, profile, ("--exact", name, "--test-threads=1")) as app:
        assert_quick_exit(app, 0)
        if (scratch / "maintenance-observed").read_bytes() != b"exited":
            raise AssertionError("The private-hive child did not execute the desktop entry point")
        exe.rename(exe.with_suffix(".moved"))


def main():
    if os.name != "nt":
        raise SystemExit("The startup observer requires Windows")
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--application", type=Path)
    mode.add_argument("--hive-test", type=Path)
    args = parser.parse_args()
    target = Path(__file__).resolve().parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="session-startup-") as directory:
        scratch = Path(directory)
        profile = scratch / "profile"
        settings = profile / "localappdata" / "RiverSwarm" / "updates.json"
        settings.parent.mkdir(parents=True)
        settings.write_text('{"automatic":false,"minutes":1440}', encoding="utf8")
        if args.application:
            check_application(args.application.resolve(strict=True), scratch, profile)
        else:
            check_registry_fixture(args.hive_test.resolve(strict=True), scratch, profile)


if __name__ == "__main__":
    main()
