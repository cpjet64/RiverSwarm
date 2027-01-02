"""Bounded Win32 test desktop and process job for the packaged RiverSwarm UI."""

import ctypes as ct
from ctypes import wintypes as wt
import os
import subprocess
import time
from contextlib import contextmanager, ExitStack
from uuid import uuid4


def bind(lib, name, returns, *arguments):
    proc = getattr(lib, name)
    proc.restype = returns
    proc.argtypes = arguments
    return proc


def checked(result):
    if not result:
        raise ct.WinError(ct.get_last_error())
    return result


SIZE = ct.c_size_t
HANDLE = wt.HANDLE
POINTER = ct.c_void_p


class StartupInfo(ct.Structure):
    _fields_ = [
        ("size", wt.DWORD), ("reserved", wt.LPWSTR), ("desktop", wt.LPWSTR),
        ("title", wt.LPWSTR), ("x", wt.DWORD), ("y", wt.DWORD),
        ("w", wt.DWORD), ("h", wt.DWORD), ("x_chars", wt.DWORD), ("y_chars", wt.DWORD),
        ("fill", wt.DWORD), ("flags", wt.DWORD), ("show", wt.WORD), ("reserved_size", wt.WORD),
        ("reserved_data", POINTER), ("stdin", HANDLE), ("stdout", HANDLE), ("stderr", HANDLE),
    ]


class ProcessInfo(ct.Structure):
    _fields_ = [("process", HANDLE), ("thread", HANDLE), ("pid", wt.DWORD), ("tid", wt.DWORD)]


class BasicLimits(ct.Structure):
    _fields_ = [
        ("process_time", ct.c_int64), ("job_time", ct.c_int64), ("flags", wt.DWORD),
        ("working_min", SIZE), ("working_max", SIZE), ("process_limit", wt.DWORD),
        ("affinity", SIZE), ("priority", wt.DWORD), ("scheduling", wt.DWORD),
    ]


class Limits(ct.Structure):
    _fields_ = [
        ("basic", BasicLimits), ("io_counters", ct.c_uint64 * 6),
        ("process_memory", SIZE), ("job_memory", SIZE), ("peak_process", SIZE),
        ("peak_job", SIZE),
    ]


class Accounting(ct.Structure):
    _fields_ = [
        ("times", ct.c_int64 * 4), ("page_faults", wt.DWORD), ("total", wt.DWORD),
        ("active", wt.DWORD), ("terminated", wt.DWORD),
    ]


_USER = ct.WinDLL("user32", use_last_error=True)
_KERNEL = ct.WinDLL("kernel32", use_last_error=True)
_CALLBACK = ct.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
create_desktop = bind(_USER, "CreateDesktopW", HANDLE, wt.LPCWSTR, POINTER, POINTER,
                      wt.DWORD, wt.DWORD, POINTER)
close_desktop = bind(_USER, "CloseDesktop", wt.BOOL, HANDLE)
enum_desktop = bind(_USER, "EnumDesktopWindows", wt.BOOL, HANDLE, _CALLBACK, wt.LPARAM)
enum_children = bind(_USER, "EnumChildWindows", wt.BOOL, wt.HWND, _CALLBACK, wt.LPARAM)
get_child = bind(_USER, "GetDlgItem", wt.HWND, wt.HWND, ct.c_int)
get_pid = bind(_USER, "GetWindowThreadProcessId", wt.DWORD, wt.HWND, ct.POINTER(wt.DWORD))
class_name = bind(_USER, "GetClassNameW", ct.c_int, wt.HWND, wt.LPWSTR, ct.c_int)
send = bind(_USER, "SendMessageTimeoutW", wt.LPARAM, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM,
            wt.UINT, wt.UINT, ct.POINTER(SIZE))
create_job = bind(_KERNEL, "CreateJobObjectW", HANDLE, POINTER, wt.LPCWSTR)
set_job = bind(_KERNEL, "SetInformationJobObject", wt.BOOL, HANDLE, ct.c_int, POINTER, wt.DWORD)
query_job = bind(_KERNEL, "QueryInformationJobObject", wt.BOOL, HANDLE, ct.c_int,
                 POINTER, wt.DWORD, POINTER)
create_process = bind(_KERNEL, "CreateProcessW", wt.BOOL, wt.LPCWSTR, wt.LPWSTR, POINTER,
                      POINTER, wt.BOOL, wt.DWORD, POINTER, wt.LPCWSTR,
                      ct.POINTER(StartupInfo), ct.POINTER(ProcessInfo))
assign = bind(_KERNEL, "AssignProcessToJobObject", wt.BOOL, HANDLE, HANDLE)
resume = bind(_KERNEL, "ResumeThread", wt.DWORD, HANDLE)
wait = bind(_KERNEL, "WaitForSingleObject", wt.DWORD, HANDLE, wt.DWORD)
terminate = bind(_KERNEL, "TerminateProcess", wt.BOOL, HANDLE, wt.UINT)
terminate_job = bind(_KERNEL, "TerminateJobObject", wt.BOOL, HANDLE, wt.UINT)
close = bind(_KERNEL, "CloseHandle", wt.BOOL, HANDLE)


def until(predicate, seconds=12):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.05)
    raise TimeoutError(f"Timed out waiting for {predicate.__name__}")


def windows(enumerator, parent):
    found = []

    @_CALLBACK
    def collect(hwnd, _):
        found.append(hwnd)
        return True

    enumerator(parent, collect, 0)
    return found


def window_class(hwnd):
    buf = ct.create_unicode_buffer(256)
    checked(class_name(hwnd, buf, len(buf)))
    return buf.value


def message(hwnd, code, wparam=0, lparam=0):
    result = SIZE()
    checked(send(hwnd, code, wparam, lparam, 2, 3000, ct.byref(result)))
    return result.value


def label(hwnd):
    buffer = ct.create_unicode_buffer(4096)
    message(hwnd, 0x000D, len(buffer), ct.addressof(buffer))  # WM_GETTEXT
    return buffer.value


def processes(job):
    record = Accounting()
    checked(query_job(job, 1, ct.byref(record), ct.sizeof(record), None))
    return record


class App:
    def __init__(self, desktop, job, process):
        self.desktop = desktop
        self.job = job
        self.process = process

    def window(self):
        if wait(self.process.process, 0) != 258:
            raise RuntimeError("The desktop application exited before its window was ready")
        for hwnd in windows(enum_desktop, self.desktop):
            pid = wt.DWORD()
            get_pid(hwnd, ct.byref(pid))
            if pid.value == self.process.pid and window_class(hwnd) == "RiverSwarmDesktop":
                return hwnd
        return None

    def assert_no_worker(self):
        count = processes(self.job)
        if count.total != 1:
            raise AssertionError(f"Automatic checks disabled, observed {count.total - 1} child processes")

    def close_normally(self, hwnd):
        message(hwnd, 0x0010)  # WM_CLOSE
        if wait(self.process.process, 5000) != 0:
            raise RuntimeError("The desktop application did not exit after WM_CLOSE")


def environment(vars_):
    items = sorted(vars_.items(), key=lambda item: item[0].casefold())
    return ct.create_unicode_buffer("\0".join(f"{key}={value}" for key, value in items) + "\0\0")


def make_job(no_children):
    job = checked(create_job(None, None))
    limits = Limits()
    limits.basic.flags = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if no_children:
        limits.basic.flags |= 0x0008  # JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        limits.basic.process_limit = 1
    try:
        checked(set_job(job, 9, ct.byref(limits), ct.sizeof(limits)))
        return job
    except BaseException:
        close(job)
        raise


def start(executable, profile, desktop, job, arguments):
    proc = ProcessInfo()
    startup = StartupInfo()
    startup.size = ct.sizeof(startup)
    startup.desktop = desktop
    settings = {key: os.environ[key] for key in (
        "SystemRoot", "WINDIR", "SystemDrive", "COMSPEC", "ProgramFiles", "ProgramFiles(x86)",
        "ProgramW6432", "PATH", "PATHEXT", "PSModulePath", "NUMBER_OF_PROCESSORS",
    ) if key in os.environ}
    settings.update({key: str(profile / key.lower()) for key in (
        "LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "USERPROFILE",
    )})
    settings["RIVERSWARM_HOME"] = str(profile / "guests")
    settings["RIVERSWARM_QEMU"] = str(profile / "missing-engine.exe")
    for key in ("LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "USERPROFILE"):
        os.makedirs(settings[key], exist_ok=True)
    command = ct.create_unicode_buffer(subprocess.list2cmdline([str(executable), *arguments]))
    env = environment(settings)
    flags = 0x08000000 | 0x00000400 | 0x00000004  # NO_WINDOW, UNICODE_ENVIRONMENT, SUSPENDED
    checked(create_process(str(executable), command, None, None, False, flags,
                           env, str(executable.parent), ct.byref(startup), ct.byref(proc)))
    try:
        checked(assign(job, proc.process))
        if resume(proc.thread) == 0xFFFFFFFF:
            raise ct.WinError(ct.get_last_error())
        return proc
    except BaseException:
        checked(terminate(proc.process, 1))
        if wait(proc.process, 5000) != 0:
            raise RuntimeError("Failed to contain the suspended application")
        close(proc.process)
        raise
    finally:
        close(proc.thread)


@contextmanager
def private_app(executable, profile, arguments=(), *, no_children=False):
    name = "RiverSwarmTest-" + uuid4().hex
    with ExitStack() as cleanup:
        desk = checked(create_desktop(name, None, None, 0, 0x01FF, None))
        cleanup.callback(lambda: checked(close_desktop(desk)))
        job = make_job(no_children)
        cleanup.callback(lambda: checked(close(job)))
        proc = start(executable, profile, name, job, arguments)
        cleanup.callback(lambda: checked(close(proc.process)))
        try:
            yield App(desk, job, proc)
        finally:
            checked(terminate_job(job, 1))
            if wait(proc.process, 5000) != 0:
                raise RuntimeError("The test desktop process did not terminate")
            until(lambda: processes(job).active == 0, seconds=5)
