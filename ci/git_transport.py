"""Isolated Git subprocesses for RiverSwarm's protected mirror job."""

import base64
import errno
import os
import shutil
import signal
import stat
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


class GitFailure(RuntimeError):
    pass


class StorageFailure(GitFailure):
    pass


stop_requested = False


@contextmanager
def cancellation_signals():
    global stop_requested

    def request_stop(_signum, _frame):
        global stop_requested
        stop_requested = True

    previous = signal.signal(signal.SIGTERM, request_stop)
    try:
        yield
    finally:
        signal.signal(signal.SIGTERM, previous)
        stop_requested = False


def storage_error(exc):
    return (exc.errno in (errno.ENOSPC, getattr(errno, "EDQUOT", -1))
            or getattr(exc, "winerror", 0) in (39, 112))


def remove_readonly(action, path, error):
    if not isinstance(error[1], PermissionError):
        raise error[1]
    os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
    action(path)


@contextmanager
def scratch_repository(workspace, *, prefix=".riverswarm-refs-"):
    root = Path(workspace).resolve()
    scratch = Path(tempfile.mkdtemp(prefix=prefix, dir=root))
    retain = False
    try:
        yield scratch
    except StorageFailure:
        retain = True
        raise
    except OSError as exc:
        retain = storage_error(exc)
        raise
    finally:
        if not retain:
            if scratch.resolve().parent != root or scratch.is_symlink():
                raise GitFailure("Unexpected ref-sync scratch path.")
            shutil.rmtree(scratch, onerror=remove_readonly)


def git_environment(path, *, endpoint=None, username=None, token=None, local=False):
    # Runner jobs may set trace, askpass, local configuration or other credentials.
    # Only the variables needed to locate native programs and libraries are passed.
    env = {key: os.environ[key] for key in
           ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "TEMP", "TMP", "TMPDIR")
           if key in os.environ}
    env.update({
        "LC_ALL": "C", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CEILING_DIRECTORIES": str(path.parent), "GIT_TERMINAL_PROMPT": "0",
        "GIT_ALLOW_PROTOCOL": "file" if local else "https",
    })
    settings = {"credential.helper": "", "http.followRedirects": "false",
                "core.hooksPath": str(path / "disabled-hooks"), "gc.auto": "0",
                "maintenance.auto": "false", "fetch.recurseSubmodules": "false"}
    if token and not local:
        encoded = base64.b64encode(f"{username}:{token}".encode()).decode("ascii")
        settings[f"http.{endpoint}.extraHeader"] = "Authorization: Basic " + encoded
    for index, (key, value) in enumerate(settings.items()):
        env[f"GIT_CONFIG_KEY_{index}"] = key
        env[f"GIT_CONFIG_VALUE_{index}"] = value
    env["GIT_CONFIG_COUNT"] = str(len(settings))
    return env


def terminate_tree(proc, env):
    if os.name == "nt":
        tool = Path(env["SystemRoot"]) / "System32" / "taskkill.exe"
        try:
            subprocess.run([str(tool), "/PID", str(proc.pid), "/T", "/F"], env=git_environment(Path.cwd()),
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           creationflags=subprocess.CREATE_NO_WINDOW, timeout=15, check=False)
        except (OSError, subprocess.TimeoutExpired):
            pass
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if proc.poll() is None:
        proc.kill()
    try:
        proc.communicate(timeout=15)
    except subprocess.TimeoutExpired:
        proc.stdout.close()
        proc.stderr.close()
        proc.wait(timeout=15)
        raise GitFailure("Git helper cleanup could not be verified.") from None


def git(path, args, *, endpoint=None, username=None, token=None, local=False, check=True):
    if stop_requested:
        raise GitFailure("Ref synchronization was cancelled.")
    env = git_environment(path, endpoint=endpoint, username=username, token=token, local=local)
    options = ({"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt"
               else {"start_new_session": True})
    with subprocess.Popen(["git", *args], cwd=path, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, **options) as proc:
        deadline = time.monotonic() + 240
        try:
            while True:
                if stop_requested:
                    raise GitFailure("Ref synchronization was cancelled.")
                if time.monotonic() >= deadline:
                    raise GitFailure(f"Git {args[0]} timed out.")
                try:
                    out, err = proc.communicate(timeout=1)
                    break
                except subprocess.TimeoutExpired:
                    continue
        except BaseException:
            terminate_tree(proc, env)
            raise
    if proc.returncode and any(text in err.lower() for text in (
            b"no space left", b"disk quota exceeded", b"not enough space", b"disk full")):
        raise StorageFailure("Storage exhausted. Ref reconciliation stopped and scratch was retained.")
    if check and proc.returncode:
        # Server errors and git/curl traces can contain credentials. Never replay them.
        raise GitFailure(f"Git {args[0]} failed with exit status {proc.returncode}.")
    return proc.returncode, out
