"""Exercise the Windows VM library on a hidden desktop without booting a guest."""

import argparse
import ctypes as ct
from ctypes import wintypes as wt
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
from uuid import uuid4

from desktop import check_window, require

if os.name == "nt":
    import _winapi
    import native_desktop as ui

    is_visible = ui.bind(ui._USER, "IsWindowVisible", wt.BOOL, wt.HWND)
    station = ui.bind(ui._USER, "GetProcessWindowStation", wt.HANDLE)
    user_info = ui.bind(ui._USER, "GetUserObjectInformationW", wt.BOOL, wt.HANDLE, ct.c_int,
                        ct.c_void_p, wt.DWORD, ct.c_void_p)
    window_long = ui.bind(ui._USER, "GetWindowLongW", wt.LONG, wt.HWND, ct.c_int)
    parent = ui.bind(ui._USER, "GetParent", wt.HWND, wt.HWND)
    enabled = ui.bind(ui._USER, "IsWindowEnabled", wt.BOOL, wt.HWND)
    post = ui.bind(ui._USER, "PostMessageW", wt.BOOL, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)
    bounds = ui.bind(ui._USER, "GetWindowRect", wt.BOOL, wt.HWND, ct.POINTER(wt.RECT))

LIST, NEW, REFRESH, DETAILS = 201, 202, 203, 204
START, ISO, STOP, FORCE, REMOVE = 205, 206, 207, 208, 209
STATUS, EMPTY = 210, 212
NAME, CPUS, MEMORY, DISK, ACCEL, CREATE, CANCEL = range(220, 227)
FIRST, SECOND = "Astra & Luna Ω", "Borealis"
BM_CLICK, WM_SETTEXT = 0x00F5, 0x000C
LB_GETCOUNT, LB_GETCURSEL, LB_GETTEXT, LB_SETCURSEL = 0x018B, 0x0188, 0x0189, 0x0186
CB_GETCOUNT, CB_SETCURSEL = 0x0146, 0x014E
IDYES, IDNO = 6, 7


def interactive_station():
    # USEROBJECTFLAGS is two BOOLs and a DWORD. UOI_FLAGS = 1, WSF_VISIBLE = 1.
    flags = (wt.DWORD * 3)()
    ui.checked(user_info(ui.checked(station()), 1, ct.byref(flags), ct.sizeof(flags), None))
    return bool(flags[2] & 1)


def shown_by_application(hwnd):
    # IsWindowVisible walks through the desktop itself. A CI service's
    # station can never be displayed. Still require WS_VISIBLE on the
    # control and every application parent up to its top-level window.
    while hwnd:
        style = window_long(hwnd, -16)  # GWL_STYLE
        if not style & 0x10000000:
            return False
        if not style & 0x40000000:  # WS_CHILD
            return True
        hwnd = parent(hwnd)
    return False


def visible(hwnd):
    if interactive_station():
        return bool(is_visible(hwnd))
    return shown_by_application(hwnd)


def child(hwnd, control):
    return ui.checked(ui.get_child(hwnd, control))


def click(hwnd, control):
    require(control in (NEW, REFRESH, REMOVE, CREATE, CANCEL), "Unsafe test action")
    button = child(hwnd, control)
    require(visible(button) and enabled(button), f"Button {control} unavailable")
    if control == REMOVE:
        # The owner enters a modal loop and cannot return until we answer.
        ui.checked(post(button, BM_CLICK, 0, 0))
    else:
        ui.message(button, BM_CLICK)


def enter(hwnd, control, value):
    field = child(hwnd, control)
    require(visible(field) and enabled(field), f"Field {control} unavailable")
    text = ct.create_unicode_buffer(value)
    ui.checked(ui.message(field, WM_SETTEXT, lparam=ct.addressof(text)))
    require(ui.label(field) == value, f"Field {control} did not keep its value")


def box(hwnd):
    result = wt.RECT()
    ui.checked(bounds(hwnd, ct.byref(result)))
    return result


def check_layout(hwnd, controls):
    parent = box(hwnd)
    boxes = {}
    for control in (*controls, STATUS, 101, 102, 103, 104, 105, 106, 107, 108, 110):
        handle = child(hwnd, control)
        require(visible(handle), f"Control {control} is hidden")
        rect = box(handle)
        require(parent.left <= rect.left < rect.right <= parent.right and
                parent.top <= rect.top < rect.bottom <= parent.bottom, f"Clipped control {control}")
        for other, prev in boxes.items():
            require(rect.right <= prev.left or rect.left >= prev.right or
                    rect.top >= prev.bottom or rect.bottom <= prev.top,
                    f"Controls {control} and {other} overlap")
        boxes[control] = rect


def open_library(app, version):
    try:
        ui.until(lambda: (window := app.window()) and visible(window))
    except TimeoutError as error:
        window = app.window()
        style = window_long(window, -16) if window else 0
        raise AssertionError(f"Window present={bool(window)}, style={style:#x}, "
                             f"interactive station={interactive_station()}") from error
    hwnd, _, _ = check_window(ui, app, version, 17)
    require(visible(hwnd), "Desktop window was never shown on the private desktop")
    warning = ui.label(child(hwnd, 110))
    require("development preview" in warning.casefold(), "Missing development warning")
    app.assert_no_worker()
    return hwnd


def empty_library(hwnd):
    check_layout(hwnd, [NEW, REFRESH, EMPTY, START, ISO, STOP, FORCE, REMOVE])
    require("No virtual machines" in ui.label(child(hwnd, EMPTY)), "Missing empty library guidance")
    require(not visible(child(hwnd, LIST)), "Empty library shows stale rows")
    for button in (START, ISO, STOP, FORCE, REMOVE):
        require(not enabled(child(hwnd, button)), "Action enabled with no VM")


def disks(home):
    result = set()
    for disk in (home / "machines").glob("*/disk.raw"):
        require(disk.resolve().is_relative_to(home.resolve()) and disk.is_file(),
                "Unexpected VM storage location")
        require(re.fullmatch("[a-f0-9]{32}", disk.parent.name), "Unstable VM directory identity")
        result.add(disk)
    return result


def check_invalid(hwnd, home):
    click(hwnd, NEW)
    check_layout(hwnd, [NAME, CPUS, MEMORY, DISK, ACCEL, CREATE, CANCEL])
    enter(hwnd, NAME, "   ")
    click(hwnd, CREATE)
    require("name" in ui.label(child(hwnd, STATUS)).casefold(), "Missing name validation")
    enter(hwnd, NAME, FIRST)
    for control, bad, good, detail in (
        (CPUS, "65", "1", "cpu"), (MEMORY, "127", "768", "memory"), (DISK, "63", "64", "disk")
    ):
        enter(hwnd, control, bad)
        click(hwnd, CREATE)
        require(detail in ui.label(child(hwnd, STATUS)).casefold(), f"Missing {detail} validation")
        require(ui.label(child(hwnd, NAME)) == FIRST, "Invalid input discarded the form")
        require(not disks(home), "Invalid configuration created a virtual disk")
        enter(hwnd, control, good)
    click(hwnd, CANCEL)
    empty_library(hwnd)
    require(not disks(home), "Cancel created a virtual disk")


def rows(hwnd):
    handle = child(hwnd, LIST)
    count = ui.message(handle, LB_GETCOUNT)
    require(count <= 2, f"Unexpected VM count {count}")
    names = []
    for index in range(count):
        buf = ct.create_unicode_buffer(256)
        ui.message(handle, LB_GETTEXT, index, ct.addressof(buf))
        names.append(buf.value)
    return names


def select(hwnd, name, disk_size, mode):
    listing = rows(hwnd)
    chosen = [index for index, row in enumerate(listing) if row.endswith(name)]
    require(len(chosen) == 1, f"Missing or duplicate VM {name!r} in {listing!r}")
    index = chosen[0]
    require(listing[index].startswith("Stopped"), "Guest was unexpectedly started")
    handle = child(hwnd, LIST)
    require(ui.message(handle, LB_SETCURSEL, index) == index, "Cannot select VM")
    ui.message(hwnd, 0x0111, LIST | (1 << 16), handle)  # WM_COMMAND, LBN_SELCHANGE
    click(hwnd, REFRESH)
    selected = ui.message(handle, LB_GETCURSEL)
    require(rows(hwnd)[selected].endswith(name), "Refresh changed the selected VM")
    details = ui.label(child(hwnd, DETAILS))
    for value in ("1 vCPU", "768 MiB RAM", f"{disk_size} MiB disk", mode):
        require(value in details, f"VM details lack {value!r}")
    for control in (START, ISO, REMOVE):
        require(enabled(child(hwnd, control)), f"Stopped VM action {control} unavailable")
    for control in (STOP, FORCE):
        require(not enabled(child(hwnd, control)), f"Stopped VM has action {control} enabled")
    check_layout(hwnd, [LIST, NEW, REFRESH, DETAILS, START, ISO, STOP, FORCE, REMOVE])


def create(hwnd, home, name, disk_size, software):
    before = disks(home)
    click(hwnd, NEW)
    enter(hwnd, NAME, name)
    enter(hwnd, CPUS, "1")
    enter(hwnd, MEMORY, "768")
    enter(hwnd, DISK, str(disk_size))
    accel = child(hwnd, ACCEL)
    require(ui.message(accel, CB_GETCOUNT) == 2, "Expected both acceleration choices")
    require(ui.message(accel, CB_SETCURSEL, int(software)) == int(software), "Cannot choose mode")
    click(hwnd, CREATE)
    require(visible(child(hwnd, LIST)), f"VM creation failed. {ui.label(child(hwnd, STATUS))}")
    selected = ui.message(child(hwnd, LIST), LB_GETCURSEL)
    require(rows(hwnd)[selected].endswith(name), "The new VM was not selected")
    select(hwnd, name, disk_size, "Software" if software else "Windows Hypervisor Platform")
    added = disks(home) - before
    require(len(added) == 1, "Expected exactly one independent new disk")
    disk = added.pop()
    require(disk.stat().st_size == disk_size * 1024 * 1024, "Disk length differs from requested MiB")
    # Both disks are disposable and stopped. A different marker on each checks identity.
    marker = uuid4().bytes
    with disk.open("r+b") as stream:
        stream.seek(4096)
        stream.write(marker)
        stream.flush()
        os.fsync(stream.fileno())
    return disk, marker


def check_marker(disk, marker):
    with disk.open("rb") as stream:
        stream.seek(4096)
        require(stream.read(len(marker)) == marker, "Private virtual disk data changed")


def confirmation(app):
    for dialog in ui.windows(ui.enum_desktop, app.desktop):
        pid = wt.DWORD()
        ui.get_pid(dialog, ct.byref(pid))
        if (pid.value == app.process.pid and ui.window_class(dialog) == "#32770"
                and visible(dialog)):
            return dialog
    return None


def remove(app, hwnd, name, accept, *, blocked=False):
    before = len(rows(hwnd))
    click(hwnd, REMOVE)
    dialog = ui.until(lambda: confirmation(app))
    warning = " ".join(ui.label(w) for w in ui.windows(ui.enum_children, dialog))
    require(name in warning and "permanently" in warning and "all data" in warning,
            "Removal did not identify the selected VM and permanent data loss")
    default = ui.message(dialog, 0x0400) & 0xFFFF  # DM_GETDEFID
    require(default == IDNO, "Destructive action was the default")
    ui.message(child(dialog, IDYES if accept else IDNO), BM_CLICK)
    ui.until(lambda: enabled(hwnd))
    # Windows re-enables the owner before the modal call has returned to its caller.
    if blocked:
        ui.until(lambda: "Unexpected file" in ui.label(child(hwnd, STATUS)))
        require(len(rows(hwnd)) == before, "Failed removal lost a VM")
    elif accept:
        try:
            ui.until(lambda: len(rows(hwnd)) == before - 1 and
                     ui.label(child(hwnd, STATUS)).startswith("Removed "))
        except TimeoutError as error:
            raise AssertionError(f"Removal incomplete. {ui.label(child(hwnd, STATUS))}") from error
    app.assert_no_worker()


def check_duplicate(hwnd, home):
    before = disks(home)
    click(hwnd, NEW)
    enter(hwnd, NAME, FIRST.lower())
    enter(hwnd, DISK, "64")
    click(hwnd, CREATE)
    require("already in use" in ui.label(child(hwnd, STATUS)), "Duplicate name was accepted")
    require(disks(home) == before, "Duplicate name created an extra disk")
    click(hwnd, CANCEL)


def round_trip(exe, profile, version):
    home = profile / "guests"
    with ui.private_app(exe, profile) as app:
        hwnd = open_library(app, version)
        empty_library(hwnd)
        check_invalid(hwnd, home)
        first = create(hwnd, home, FIRST, 64, True)
        check_duplicate(hwnd, home)
        second = create(hwnd, home, SECOND, 96, False)
        require((home / "library.sqlite3").is_file(), "Missing isolated library")
        app.assert_no_worker()
        app.close_normally(hwnd)
    with ui.private_app(exe, profile) as app:
        hwnd = open_library(app, version)
        require(len(rows(hwnd)) == 2, "Desktop restart lost a VM")
        select(hwnd, FIRST, 64, "Software")
        remove(app, hwnd, FIRST, False)
        require(len(rows(hwnd)) == 2, "Declining the warning removed a VM")
        foreign = first[0].parent / "operator-notes.txt"
        foreign.write_bytes(b"private fixture")
        remove(app, hwnd, FIRST, True, blocked=True)
        require(foreign.read_bytes() == b"private fixture", "Unexpected file was altered")
        foreign.unlink()
        check_marker(*first)
        check_marker(*second)
        remove(app, hwnd, FIRST, True)
        require(not first[0].parent.exists() and len(rows(hwnd)) == 1, "Confirmed deletion failed")
        select(hwnd, SECOND, 96, "Windows Hypervisor Platform")
        check_marker(*second)
        app.close_normally(hwnd)
    with ui.private_app(exe, profile) as app:
        hwnd = open_library(app, version)
        require(len(rows(hwnd)) == 1, "VM removal did not survive a desktop restart")
        select(hwnd, SECOND, 96, "Windows Hypervisor Platform")
        check_marker(*second)
        remove(app, hwnd, SECOND, True)
        empty_library(hwnd)
        require(not disks(home), "Deleted VM left a virtual disk behind")
        app.close_normally(hwnd)


def missing_engine(exe, profile, version):
    home = profile / "guests"
    require(not (profile / "missing-engine.exe").exists(), "Expected an absent engine")
    # Also prohibit child processes in case the app ever ignores the override.
    with ui.private_app(exe, profile, no_children=True) as app:
        hwnd = open_library(app, version)
        saved = create(hwnd, home, FIRST, 64, True)
        ui.message(child(hwnd, START), BM_CLICK)
        ui.until(lambda: "RIVERSWARM_QEMU" in ui.label(child(hwnd, STATUS)))
        require(rows(hwnd)[0].startswith("Failed"), "A failed start looked like a running VM")
        require(enabled(child(hwnd, START)), "Cannot retry after correcting the engine path")
        require(not enabled(child(hwnd, FORCE)), "A failed start offers force stop")
        check_marker(*saved)
        app.assert_no_worker()
        app.close_normally(hwnd)
    with ui.private_app(exe, profile, no_children=True) as app:
        hwnd = open_library(app, version)
        require(rows(hwnd)[0].startswith("Failed"), "Desktop restart lost the failed state")
        require("RIVERSWARM_QEMU" in ui.label(child(hwnd, STATUS)), "Missing recovery hint")
        check_marker(*saved)
        remove(app, hwnd, FIRST, True)
        empty_library(hwnd)
        app.close_normally(hwnd)


def redirected_library(exe, profile, version):
    foreign = profile / "unrelated"
    foreign.mkdir()
    marker = foreign / "keep.txt"
    marker.write_bytes(b"not a VM")
    home = profile / "guests"
    for link in (home, home / "machines"):
        link.parent.mkdir(exist_ok=True)
        _winapi.CreateJunction(str(foreign), str(link))
        try:
            with ui.private_app(exe, profile, no_children=True) as app:
                hwnd = open_library(app, version)
                require(not enabled(child(hwnd, NEW)), "Creation allowed under a junction")
                require("Cannot read the VM library" in ui.label(child(hwnd, STATUS)),
                        "Missing redirection warning")
                click(hwnd, REFRESH)
                require(not enabled(child(hwnd, NEW)), "Refresh accepted a junction")
                app.close_normally(hwnd)
        finally:
            # Remove just this directory entry, never traverse the junction.
            link.rmdir()
        require(list(foreign.iterdir()) == [marker], "The external target received VM files")
        require(marker.read_bytes() == b"not a VM", "The external file changed")


def recovery(exe, profile, version):
    blocked = profile / "guests"
    blocked.write_bytes(b"fixture")
    with ui.private_app(exe, profile) as app:
        hwnd = open_library(app, version)
        require(not enabled(child(hwnd, NEW)), "Unavailable library allowed creation")
        require("Cannot read the VM library" in ui.label(child(hwnd, STATUS)), "Missing library error")
        require(blocked.read_bytes() == b"fixture", "Library replaced a pre-existing file")
        blocked.unlink()
        click(hwnd, REFRESH)
        empty_library(hwnd)
        require(enabled(child(hwnd, NEW)), "Library did not recover on Refresh")
        app.assert_no_worker()
        app.close_normally(hwnd)


def main():
    if os.name != "nt":
        print("SKIP Windows desktop acceptance requires Windows.")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--executable", type=Path, required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    print(f"Private desktop on an interactive window station: {interactive_station()}")
    root = Path(__file__).resolve().parents[2]
    scratch = root / "target"
    scratch.mkdir(exist_ok=True)
    require(scratch.resolve() == scratch, "The target directory must be private to this checkout")
    with tempfile.TemporaryDirectory(dir=scratch, prefix="vm-desktop-") as folder:
        exe = Path(folder) / "riverswarm-desktop.exe"
        shutil.copyfile(args.executable.resolve(strict=True), exe)
        for scenario in (round_trip, missing_engine, redirected_library, recovery):
            profile = Path(folder) / scenario.__name__
            config = profile / "localappdata" / "RiverSwarm" / "updates.json"
            config.parent.mkdir(parents=True)
            config.write_text(json.dumps({"automatic": False, "minutes": 17}), encoding="utf-8")
            scenario(exe, profile, args.version)
    print("Verified Windows VM creation, settings, restart, disk identity, missing engine, "
          "junction rejection, removal consent and recovery without a guest boot.")


if __name__ == "__main__":
    main()
