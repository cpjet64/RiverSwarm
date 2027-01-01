"""Exercise a real RiverSwarm desktop in a private window station desktop."""

import argparse
import ctypes as ct
import json
import os
from pathlib import Path
import tempfile
import time


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def controls(ui, hwnd):
    children = ui.windows(ui.enum_children, hwnd)
    return {ui.label(child).replace("&", ""): child for child in children
            if ui.window_class(child).lower() == "button"}


def numeric_editor(ui, hwnd):
    numbers = [child for child in ui.windows(ui.enum_children, hwnd)
               if ui.window_class(child).lower() == "edit" and ui.label(child).isdecimal()]
    require(len(numbers) == 1, "Expected one numeric check-interval control")
    return numbers[0]


def check_window(ui, app, version, minutes):
    hwnd = ui.until(app.window)
    require(ui.label(hwnd) == f"RiverSwarm {version}", "Wrong window title or version")
    buttons = controls(ui, hwnd)
    required = {"Check automatically", "Save settings", "Check now"}
    require(required <= buttons.keys(), f"Missing update controls: {required - buttons.keys()}")
    require(ui.message(buttons["Check automatically"], 0x00F0) == 0,
            "Automatic checks were enabled despite the saved opt-out")
    field = numeric_editor(ui, hwnd)
    require(ui.label(field) == str(minutes), "Displayed check interval differs from saved settings")
    return hwnd, buttons, field


def exercise(executable, version, profile, observe_seconds=65):
    import native_desktop as ui

    config = profile / "localappdata" / "RiverSwarm" / "updates.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"automatic": False, "minutes": 17}), encoding="utf-8")
    with ui.private_app(executable, profile) as app:
        hwnd, buttons, field = check_window(ui, app, version, 17)
        entry = ct.create_unicode_buffer("1")
        ui.message(field, 0x000C, lparam=ct.addressof(entry))  # WM_SETTEXT
        ui.message(buttons["Save settings"], 0x00F5)  # BM_CLICK
        ui.until(lambda: json.loads(config.read_text(encoding="utf-8-sig")).get("minutes") == 1)
        require(json.loads(config.read_text(encoding="utf-8-sig"))["automatic"] is False,
                "Saving the new interval re-enabled automatic checking")
        app.assert_no_worker()
        app.close_normally(hwnd)
    with ui.private_app(executable, profile) as app:
        hwnd, _, _ = check_window(ui, app, version, 1)
        deadline = time.monotonic() + observe_seconds
        while time.monotonic() < deadline:
            app.assert_no_worker()
            time.sleep(max(0, min(0.5, deadline - time.monotonic())))
        app.assert_no_worker()
        app.close_normally(hwnd)


def manual_check(executable, version, profile, *, tampered):
    import native_desktop as ui

    config = profile / "localappdata" / "RiverSwarm" / "updates.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"automatic": False, "minutes": 17}), encoding="utf-8")
    with ui.private_app(executable, profile) as app:
        hwnd, buttons, _ = check_window(ui, app, version, 17)
        status = ui.checked(ui.get_child(hwnd, 105))
        ui.message(buttons["Check now"], 0x00F5)
        if tampered:
            ui.until(lambda: "could not be verified" in ui.label(status).casefold())
            app.assert_no_worker()
        else:
            def finished():
                text = ui.label(status)
                if "failed" in text.casefold() or "could not" in text.casefold():
                    raise RuntimeError(f"Manual release check failed: {text}")
                return text if (text == "No newer stable release is available."
                                or (text.startswith("RiverSwarm ") and text.endswith(" is available."))) else None

            result = ui.until(finished, seconds=105)
            require(ui.processes(app.job).total > 1, "Check now did not invoke the packaged update worker")
            if result.startswith("RiverSwarm "):
                require(ui.label(ui.checked(ui.get_child(hwnd, 106))).strip(), "Available update lacks release notes")
                ui.message(buttons["Defer"], 0x00F5)
        app.close_normally(hwnd)


def main():
    if os.name != "nt":
        print("SKIP: packaged desktop acceptance requires Windows")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--executable", type=Path, required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    scratch = root / "target"
    scratch.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="windows-desktop-") as folder:
        exercise(args.executable.resolve(strict=True), args.version, Path(folder))
    print("Verified the title bar, update controls, persistent interval and opt-out through a full check interval.")


if __name__ == "__main__":
    main()
