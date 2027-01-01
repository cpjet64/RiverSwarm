"""Check the two Windows Setup scope selections and exit both dialogs through Cancel."""

import ctypes as ct
from ctypes import wintypes as wt


def setup_window(ui, app, title):
    if ui.wait(app.process.process, 0) != 258:
        raise RuntimeError("Setup exited before displaying its scope selector")
    for hwnd in ui.windows(ui.enum_desktop, app.desktop):
        pid = wt.DWORD()
        ui.get_pid(hwnd, ct.byref(pid))
        if (pid.value == app.process.pid and ui.window_class(hwnd) == "#32770"
                and ui.label(hwnd) == title):
            return hwnd
    return None


def check_cancel(setup, version, scratch):
    import native_desktop as ui

    title = f"RiverSwarm {version} Setup"
    get_exit = ui.bind(ui._KERNEL, "GetExitCodeProcess", wt.BOOL, wt.HANDLE, ct.POINTER(wt.DWORD))
    for choose_system in (False, True):
        with ui.private_app(setup, scratch / f"setup-profile-{int(choose_system)}") as app:
            dialog = ui.until(lambda: setup_window(ui, app, title))
            buttons = {}
            for child in ui.windows(ui.enum_children, dialog):
                if ui.window_class(child).casefold() == "button":
                    caption = ui.label(child).replace("&", "").splitlines()
                    if caption:
                        buttons[caption[0]] = child
            for name in ("Just for me", "All users", "Install", "Cancel"):
                if name not in buttons:
                    raise AssertionError(f"Setup has no {name!r} control")
            user, system = buttons["Just for me"], buttons["All users"]
            if ui.message(user, 0x00F0) != 1 or ui.message(system, 0x00F0) != 0:
                raise AssertionError("Setup did not default to installation for the current user")
            if choose_system:
                # Only a radio selection and Cancel are permitted in this non-installing test.
                ui.message(dialog, 0x0400 + 110, 102)  # TDM_CLICK_RADIO_BUTTON
                if ui.message(system, 0x00F0) != 1 or ui.message(user, 0x00F0) != 0:
                    raise AssertionError("Setup did not select All users")
            ui.message(dialog, 0x0400 + 102, 2)  # TDM_CLICK_BUTTON(IDCANCEL)
            if ui.wait(app.process.process, 5000) != 0:
                raise AssertionError("Setup did not exit after Cancel")
            code = wt.DWORD()
            ui.checked(get_exit(app.process.process, ct.byref(code)))
            if code.value != 1223 or ui.processes(app.job).total != 1:
                raise AssertionError(f"Cancel must exit 1223 without launching installation (got {code.value})")


def smoke_test():
    """Apply the release activation manifest to a local stub. Never press Install."""
    import argparse
    import os
    from pathlib import Path
    import shutil
    import subprocess
    import sys
    import tempfile
    import zipfile

    if os.name != "nt":
        raise SystemExit("The Setup dialog requires Windows.")
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--stub", type=Path, required=True)
    args.add_argument("--version", required=True)
    options = args.parse_args()
    root = Path(__file__).resolve().parents[2]
    tool = root / "packaging/windows/setup_resources.py"
    cache = root / "target"
    cache.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache, prefix="setup-dialog-") as temp:
        scratch = Path(temp)
        stub = scratch / "fixture-setup.exe"
        archive = scratch / "fixture.zip"
        shutil.copyfile(options.stub.resolve(strict=True), stub)
        with zipfile.ZipFile(archive, "x") as payload:
            payload.writestr("fixture.txt", b"No installable payload.")
        subprocess.run([sys.executable, "-B", tool, "embed", stub, archive],
                       check=True, timeout=30, creationflags=subprocess.CREATE_NO_WINDOW)
        check_cancel(stub, options.version, scratch)
    print("Verified both setup choices and cancellation without installing or requesting elevation.")


if __name__ == "__main__":
    smoke_test()
