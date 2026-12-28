#!/usr/bin/env python3
"""Launch the exact standalone PE on native Windows, not merely link/check it.

Only an isolated empty library and child config dirs are used. No existing
library is read. Success is a visible, responsive GPUI window with the exact
expected title and an actual library index; a startup error dialog is failure.
This is a startup gate, not a claim of GPU pixel fidelity or feature parity.
"""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sqlite3
import sys
import time
import uuid

def file_hash(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def usable(windows, expected):
    return [w for w in windows if w["title"] == expected
            and w["class"] == "Zed::Window" and w["responsive"]
            and w["width"] >= 320 and w["height"] >= 240]

def index_ready(lib):
    db = lib / "library.sqlite"
    if not db.is_file():
        return False
    try:
        with sqlite3.connect(db.as_uri() + "?mode=ro", uri=True, timeout=1.0) as con:
            return (con.execute("PRAGMA quick_check").fetchone() == ("ok",)
                    and con.execute("SELECT count(*) FROM sqlite_schema WHERE type='table'").fetchone()[0] > 0)
    except sqlite3.Error:
        return False

def native_windows(pid):
    u = ctypes.WinDLL("user32", use_last_error=True)
    cb_type = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    u.EnumWindows.argtypes = [cb_type, wintypes.LPARAM]
    u.EnumWindows.restype = wintypes.BOOL
    u.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    u.GetWindowThreadProcessId.restype = wintypes.DWORD
    u.IsWindowVisible.argtypes = [wintypes.HWND]
    u.IsWindowVisible.restype = wintypes.BOOL
    u.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    u.GetWindowTextW.restype = ctypes.c_int
    u.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    u.GetClassNameW.restype = ctypes.c_int
    u.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    u.GetWindowRect.restype = wintypes.BOOL
    u.SendMessageTimeoutW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM,
                                       wintypes.LPARAM, wintypes.UINT, wintypes.UINT,
                                       ctypes.POINTER(ctypes.c_size_t)]
    u.SendMessageTimeoutW.restype = wintypes.LPARAM
    rows = []
    @cb_type
    def collect(hwnd, _):
        owner = wintypes.DWORD()
        u.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value != pid or not u.IsWindowVisible(hwnd):
            return True
        title, cls = ctypes.create_unicode_buffer(512), ctypes.create_unicode_buffer(256)
        u.GetWindowTextW(hwnd, title, len(title))
        u.GetClassNameW(hwnd, cls, len(cls))
        rect = wintypes.RECT()
        if not u.GetWindowRect(hwnd, ctypes.byref(rect)):
            return True
        result = ctypes.c_size_t()
        # WM_NULL + SMTO_ABORTIFHUNG checks the actual message loop.
        responsive = bool(u.SendMessageTimeoutW(hwnd, 0, 0, 0, 2, 1000,
                                                  ctypes.byref(result)))
        rows.append(dict(title=title.value, **{"class": cls.value},
                         width=rect.right-rect.left, height=rect.bottom-rect.top,
                         responsive=responsive))
        return True
    if not u.EnumWindows(collect, 0):
        raise ctypes.WinError(ctypes.get_last_error())
    return rows

def main():
    p = argparse.ArgumentParser()
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--timeout", type=int, default=90)
    args = p.parse_args()
    if sys.platform != "win32":
        p.error("native Windows runtime required; Linux/cross-link is not evidence")
    if not 10 <= args.timeout <= 300:
        p.error("timeout must be 10..300 seconds")
    exe = args.exe.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    lib = out / ("startup-" + uuid.uuid4().hex[:12])
    local, roaming = out / "local", out / "roaming"
    for folder in (local, roaming):
        folder.mkdir()
    env = os.environ.copy()
    for key in list(env):
        if key.startswith("LIT_"):
            env.pop(key)
    env.update(LOCALAPPDATA=str(local), APPDATA=str(roaming), LIT_LOCALE="en-US")
    expected = "litshop · " + lib.name
    report = {"passed": False, "exe_sha256": file_hash(exe), "windows": list(sys.getwindowsversion()),
              "expected_title": expected, "observed": [], "test": "native-window-startup"}
    proc = None
    try:
        with (out/"stdout.log").open("wb") as stdout, (out/"stderr.log").open("wb") as stderr:
            proc = subprocess.Popen([str(exe), str(lib)], cwd=out, env=env,
                                    stdout=stdout, stderr=stderr)
            deadline = time.monotonic() + args.timeout
            stable = None
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError("application exited before startup: " + str(proc.returncode))
                rows = native_windows(proc.pid)
                report["observed"] = rows
                # Any visible modal/error dialog during startup fails, even if title is blank.
                if any(w["class"] == "#32770" or w["title"] == "Failed to launch" for w in rows):
                    raise RuntimeError("unexpected startup dialog")
                # Hold a real responsive window for five seconds rather than accept a transient window.
                if usable(rows, expected) and index_ready(lib):
                    stable = stable or time.monotonic()
                    if time.monotonic() - stable >= 5.0:
                        report["passed"] = True
                        break
                else:
                    stable = None
                time.sleep(0.5)
            if not report["passed"]:
                raise RuntimeError("no stable responsive GPUI library window; headless or failed startup")
    except Exception as exc:
        report["error"] = str(exc)
    finally:
        if proc is not None and proc.poll() is None:
            # Only terminate this disposable process, never any existing user instance.
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=10)
        (out/"startup.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["passed"] else 1

if __name__ == "__main__":
    sys.exit(main())
