#!/usr/bin/env python3
"""Operator-staged, fixture-only Windows WebView2 physical acceptance.

No input injection or production data access. A missing proof is a failure.
Requires a dedicated offline disposable Windows account and visible desktop.
"""
import argparse
import ctypes as C
from ctypes import wintypes as W
from dataclasses import dataclass
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import time
import uuid

SHELL = ("File", "Edit", "View", "Tools", "Help", "Cedar Native Study",
         "Maple Native Report")
ATTACHMENT = "Open attachment: fixture-reader.md"
READER = ("Cedar Reader Witness", "Native desktop document")
MODAL = ("Title", "Cancel", "Create")
RENDER_CLASS = "Chrome_RenderWidgetHostHWND"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


@dataclass(frozen=True)
class Process:
    pid: int
    born: int
    parent: int
    image: str


def owned_lineage(pid, root, inventory):
    """Only live, creation-ordered ancestry reaching the exact launched process."""
    seen = set()
    while pid:
        row = inventory.get(pid)
        if row is None or pid in seen or len(seen) >= 32:
            return False
        if pid == root.pid:
            return row == root
        parent = inventory.get(row.parent)
        if parent is None or parent.born > row.born:
            return False
        seen.add(pid)
        pid = row.parent
    return False


@dataclass(frozen=True)
class Child:
    container: int
    renderer: int
    process: Process


def same_child(expected, current):
    require(expected == current, "physical WebView2 child/process changed")


def check_uia(data, child, required):
    require(data.get("schema") == 1 and data.get("hwnd") == child.renderer
            and data.get("pid") == child.process.pid and data.get("document") is True,
            "no visible UIA Document from exact renderer")
    names = data.get("names", [])
    require(isinstance(names, list) and all(isinstance(s, str) for s in names)
            and set(names) <= set(SHELL + (ATTACHMENT,)), "unexpected UIA projection")
    require(set(required) <= set(names), "canonical fixture labels not all visible")


def safe_local_appdata(value):
    path = Path(value).resolve(strict=True)
    require(path.is_absolute() and path.is_dir(), "unknown actual LocalAppData")
    # Windows Known Folder, not environment override. Never inspect real data.
    try:
        os.lstat(path / "litshop")
    except FileNotFoundError:
        pass
    else:
        raise RuntimeError("actual LocalAppData/litshop exists; use a fresh disposable account")
    return path


class ProcessRow(C.Structure):
    _fields_ = [("size", W.DWORD), ("usage", W.DWORD), ("pid", W.DWORD),
                ("heap", C.c_size_t), ("module", W.DWORD), ("threads", W.DWORD),
                ("parent", W.DWORD), ("priority", W.LONG), ("flags", W.DWORD),
                ("exe", W.WCHAR * 260)]


class Native:
    def __init__(self, desktop):
        self.d, self.u, self.k = desktop, desktop.u, desktop.k
        def bind(lib, name, args, result):
            f = getattr(lib, name)
            f.argtypes, f.restype = args, result
        for name, args, result in [
            ("GetParent", [W.HWND], W.HWND),
            ("GetAncestor", [W.HWND, W.UINT], W.HWND),
            ("IsChild", [W.HWND, W.HWND], W.BOOL),
            ("GetWindow", [W.HWND, W.UINT], W.HWND),
            ("IsWindow", [W.HWND], W.BOOL),
            ("GetWindowRect", [W.HWND, C.POINTER(W.RECT)], W.BOOL),
        ]:
            bind(self.u, name, args, result)
        for name, args, result in [
            ("OpenProcess", [W.DWORD, W.BOOL, W.DWORD], W.HANDLE),
            ("CloseHandle", [W.HANDLE], W.BOOL),
            ("GetProcessTimes", [W.HANDLE] + [C.POINTER(W.FILETIME)]*4, W.BOOL),
            ("GetExitCodeProcess", [W.HANDLE, C.POINTER(W.DWORD)], W.BOOL),
            ("QueryFullProcessImageNameW", [W.HANDLE, W.DWORD, W.LPWSTR, C.POINTER(W.DWORD)], W.BOOL),
            ("CreateToolhelp32Snapshot", [W.DWORD, W.DWORD], W.HANDLE),
            ("Process32FirstW", [W.HANDLE, C.POINTER(ProcessRow)], W.BOOL),
            ("Process32NextW", [W.HANDLE, C.POINTER(ProcessRow)], W.BOOL),
        ]:
            bind(self.k, name, args, result)

    def process(self, pid, parent):
        handle = self.k.OpenProcess(0x1000, False, pid)
        if not handle:
            return None
        try:
            times = [W.FILETIME() for _ in range(4)]
            code, length = W.DWORD(), W.DWORD(32768)
            buf = C.create_unicode_buffer(length.value)
            if not (self.k.GetExitCodeProcess(handle, C.byref(code)) and code.value == 259
                    and self.k.GetProcessTimes(handle, *(C.byref(t) for t in times))
                    and self.k.QueryFullProcessImageNameW(handle, 0, buf, C.byref(length))):
                return None
            return Process(pid, (times[0].dwHighDateTime << 32) | times[0].dwLowDateTime,
                           parent, buf.value)
        finally:
            self.k.CloseHandle(handle)

    def inventory(self):
        handle = self.k.CreateToolhelp32Snapshot(2, 0)
        require(handle and handle != C.c_void_p(-1).value, "cannot enumerate process relationships")
        try:
            parents = {}
            row = ProcessRow()
            row.size = C.sizeof(row)
            ok = self.k.Process32FirstW(handle, C.byref(row))
            require(ok, "process snapshot is empty")
            while ok:
                require(len(parents) < 16384, "process snapshot budget")
                parents[row.pid] = row.parent
                ok = self.k.Process32NextW(handle, C.byref(row))
            return parents
        finally:
            self.k.CloseHandle(handle)

    def lineage(self, root, pid, parents):
        rows = {}
        for _ in range(32):
            if pid in rows or pid not in parents:
                break
            row = self.process(pid, parents[pid])
            if row is None:
                break
            rows[pid] = row
            if pid == root.pid:
                break
            pid = row.parent
        return rows

    def cls(self, hwnd):
        buf = C.create_unicode_buffer(256)
        self.u.GetClassNameW(hwnd, buf, len(buf))
        return buf.value

    def children(self, root):
        cb = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
        self.u.EnumChildWindows.argtypes = [W.HWND, cb, W.LPARAM]
        self.u.EnumChildWindows.restype = W.BOOL
        rows = []
        @cb
        def collect(hwnd, _):
            if len(rows) >= 2048:
                return False
            rows.append(int(hwnd))
            return True
        self.u.EnumChildWindows(root, collect, 0)
        require(len(rows) < 2048, "child-window budget")
        return rows

    def child(self, hwnd, root, visible):
        parents = self.inventory()
        matches = []
        for renderer in self.children(hwnd):
            if self.cls(renderer) != RENDER_CLASS:
                continue
            pid = self.d.owner(renderer)
            rows = self.lineage(root, pid, parents)
            row = rows.get(pid)
            if (row is None or Path(row.image).name.casefold() != "msedgewebview2.exe"
                    or not owned_lineage(pid, root, rows)):
                continue
            container = self.u.GetParent(renderer)
            for _ in range(32):
                if not container or container == hwnd:
                    break
                if (self.u.GetParent(container) == hwnd and self.cls(container).casefold() == "static"
                        and self.d.owner(container) == root.pid):
                    require(self.u.IsChild(hwnd, renderer)
                            and self.u.GetAncestor(renderer, 2) == hwnd, "unexpected renderer root")
                    if bool(self.u.IsWindowVisible(renderer)) == visible and bool(
                            self.u.IsWindowVisible(container)) == visible:
                        matches.append(Child(int(container), renderer, row))
                    break
                container = self.u.GetParent(container)
        require(len(matches) == 1, "expected one owned physical WebView2 render child; fallback/ambiguity denied")
        return matches[0]

    def owner_chain(self, modal, hwnd, pid):
        for _ in range(16):
            if not modal or self.d.owner(modal) != pid:
                return False
            if modal == hwnd:
                return True
            modal = self.u.GetWindow(modal, 4)  # GW_OWNER
        return False

    def cover_check(self, hwnd, rect, root, child):
        """Conservatively reject every visible foreign top-level window above capture."""
        x0, y0, x1, y1 = rect
        # Foreground exact; even an always-on-top window must not obscure evidence.
        previous = self.u.GetWindow(hwnd, 3)  # GW_HWNDPREV
        seen = set()
        while previous:
            require(previous not in seen and len(seen) < 2048, "window Z-order cycle/budget")
            seen.add(previous)
            if self.u.IsWindowVisible(previous) and not self.u.IsIconic(previous):
                r = W.RECT()
                require(self.u.GetWindowRect(previous, C.byref(r)), "unknown occlusion")
                require(not (r.left < x1 and r.right > x0 and r.top < y1 and r.bottom > y0),
                        "foreground capture intersects another visible window")
            previous = self.u.GetWindow(previous, 3)
        # Verify representative actual pixels belong to exact allowed HWND ancestry.
        for i in range(1, 8):
            for j in range(1, 6):
                hit = self.u.WindowFromPoint(W.POINT(x0+(x1-x0)*i//8, y0+(y1-y0)*j//6))
                require(hit and (hit == hwnd or self.u.IsChild(hwnd, hit)), "foreign capture pixel")
                pid = self.d.owner(hit)
                if pid != root.pid:
                    require(child is not None and (hit == child.renderer or self.u.IsChild(child.container, hit))
                            and owned_lineage(pid, root, self.lineage(root, pid, self.inventory())),
                            "foreign renderer pixel")


class Gate:
    def __init__(self, args):
        self.args = args
        self.old = runpy.run_path(str(Path(__file__).with_name("windows-visible-ui-smoke.py")))
        self.d = self.old["Desktop"]()
        self.n = Native(self.d)
        self.exe, self.cli = args.exe.resolve(strict=True), args.cli.resolve(strict=True)
        require(self.exe.is_file() and self.cli.is_file(), "missing exact candidate executables")
        require(self.exe.parent == self.cli.parent, "GUI and CLI must be from the same candidate directory")
        require(self.exe.name.lower() == "litshop-gui.exe" and self.cli.name.lower() == "litshop.exe",
                "wrong candidate executable names")
        require(args.out.is_absolute() and not os.path.lexists(args.out), "output must be an absolute fresh fixture directory")
        self.out = args.out.resolve()
        require(not os.path.lexists(self.out), "output must be a fresh fixture directory")
        self.powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        self.helper = Path(__file__).with_name("windows-native-webview-uia.ps1")
        self.env = {k: v for k, v in os.environ.items() if k.upper() in
                    {"SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "SYSTEMDRIVE", "USERNAME",
                     "USERDOMAIN", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"}}
        self.env["PATH"] = str(self.powershell.parent) + ";" + str(Path(os.environ["SystemRoot"]) / "System32")
        # Before creating the fixture or invoking any Litshop command, reject real config.
        preflight_env = dict(self.env)
        for key in ("TEMP", "TMP"):
            if key in os.environ:
                preflight_env[key] = os.environ[key]
        known = subprocess.run([str(self.powershell), "-NoProfile", "-NonInteractive",
                                "-File", str(self.helper), "-Mode", "LocalAppData"],
                               env=preflight_env, capture_output=True, timeout=15, check=True)
        safe_local_appdata(json.loads(known.stdout.decode("utf-8-sig"))["path"])
        self.out.mkdir(parents=True, exist_ok=False)
        self.lib = self.out / ("webview-fixture-" + uuid.uuid4().hex[:12])
        for var in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
            p = self.out / var.lower(); p.mkdir()
            self.env[var] = str(p)
        self.env["LIT_LOCALE"] = "en-US"
        self.proc, self.root, self.hwnd, self.first = None, None, None, None
        self.logs = []
        self.observed_runtime = {}
        self.report = {"schema": 1, "test": "native-windows-webview2-operator", "passed": False,
                       "gui_sha256": self.digest(self.exe), "cli_sha256": self.digest(self.cli),
                       "source_commit_operator_supplied": args.source_commit, "windows": list(sys.getwindowsversion()),
                       "stages": [], "artifacts": []}

    def digest(self, path):
        return self.old["digest"](path)

    def artifact(self, path):
        size = path.stat().st_size
        require(sum(a["bytes"] for a in self.report["artifacts"]) + size <= 120*1024*1024,
                "evidence budget")
        self.report["artifacts"].append({"file": path.relative_to(self.out).as_posix(),
                                         "bytes": size, "sha256": self.digest(path)})

    def cli_run(self, *args):
        require(self.proc is None or self.proc.poll() is not None, "concurrent CLI refused")
        p = subprocess.run([str(self.cli), "--library", str(self.lib), *args],
                           cwd=self.out, env=self.env, capture_output=True, timeout=60)
        require(p.returncode == 0 and len(p.stdout) < 1000000, "fixture CLI failed")
        return p.stdout.decode("utf-8", "strict")

    def seed(self):
        self.cli_run("init")
        self.seed_id = str(uuid.UUID(self.cli_run("new", SHELL[-2]).strip()))
        other = str(uuid.UUID(self.cli_run("new", SHELL[-1]).strip()))
        require(self.seed_id != other, "fixture seed identities collide")
        self.seed_file = self.out / "fixture-reader.md"
        self.seed_file.write_text("# Cedar Reader Witness\n\nNative desktop document\n", encoding="utf-8")
        self.seed_hash = self.digest(self.seed_file)
        self.cli_run("attach", self.seed_id, str(self.seed_file))
        self.initial_list = self.cli_run("list")
        require(set(self.initial_list.splitlines()) == {self.seed_id+"\t"+SHELL[-2], other+"\t"+SHELL[-1]}, "unexpected fixture rows")
        self.initial_attachment = self.attachment_witness()

    def attachment_witness(self):
        manifest = json.loads(self.cli_run("show", self.seed_id))
        rows = manifest["attachments"]
        require(manifest["id"] == self.seed_id and manifest["title"] == SHELL[-2]
                and not manifest["deleted"] and len(rows) == 1, "fixture manifest changed")
        row = rows[0]
        aid = str(uuid.UUID(row["id"]))
        require(row["file_name"] == "fixture-reader.md" and row["version"] == 1
                and row["sha256"] == self.seed_hash
                and row["relative_path"] == "attachments/" + aid + "-v1.md", "fixture attachment identity changed")
        unit = self.lib / "units" / self.seed_id
        source = unit / row["relative_path"]
        require(source.resolve(strict=True) == source and unit.resolve(strict=True) == unit
                and source.is_file() and self.digest(source) == self.seed_hash
                and source.stat().st_size == row["size"], "physical fixture attachment changed")
        return {"id": aid, "version": 1, "sha256": self.seed_hash, "size": row["size"]}

    def wait(self, what, probe):
        print(what, flush=True)
        deadline = time.monotonic() + self.args.timeout
        while time.monotonic() < deadline:
            require(self.proc.poll() is None, "candidate exited before physical proof")
            try:
                result = probe()
                if result:
                    return result
            except RuntimeError:
                pass  # transition not yet proven; no screenshot or input
            time.sleep(.35)
        raise RuntimeError("physical stage not proven before timeout: " + what)

    def start(self):
        self.logs = [(self.out / ("candidate." + s + ".log")).open("wb") for s in ("stdout", "stderr")]
        self.proc = subprocess.Popen([str(self.exe), str(self.lib)], cwd=self.out, env=self.env,
                                     stdout=self.logs[0], stderr=self.logs[1])
        parents = self.n.inventory()
        self.root = self.n.process(self.proc.pid, parents.get(self.proc.pid, 0))
        require(self.root is not None and Path(self.root.image).samefile(self.exe), "actual launched image differs")
        def find():
            rows = [r for r in self.d.enumerate(self.root.pid) if r["class"] == "Zed::Window"
                    and r["title"] == "litshop · " + self.lib.name and r["responsive"]]
            return rows[0]["hwnd"] if len(rows) == 1 else None
        self.hwnd = self.wait("Maximize and focus the disposable Litshop window.", find)

    def check_root(self, foreground):
        parents = self.n.inventory()
        require(self.n.process(self.root.pid, parents.get(self.root.pid, 0)) == self.root
                and self.d.owner(self.hwnd) == self.root.pid, "candidate process/root identity changed")
        self.d.check(foreground, self.root.pid)

    def owned_processes(self, parents):
        allowed = []
        for pid in parents:
            current, seen = pid, set()
            # First use only snapshot edges; never open unrelated processes.
            while current in parents and current not in seen and len(seen) < 32:
                if current == self.root.pid:
                    rows = self.n.lineage(self.root, pid, parents)
                    if owned_lineage(pid, self.root, rows):
                        allowed.append(rows[pid])
                    break
                seen.add(current)
                current = parents[current]
        return allowed

    def uia(self, child, required):
        parents = self.n.inventory()
        rows = self.n.lineage(self.root, child.process.pid, parents)
        require(owned_lineage(child.process.pid, self.root, rows), "renderer is not owned")
        # UIA read-only, bounded to exact child. Allowed values only, not raw accessibility text.
        # More owned descendants may expose accessible nodes; query only edges under the trusted root.
        allowed = self.owned_processes(parents)
        self.observed_runtime.update({(p.pid, p.born):p for p in allowed
                                      if Path(p.image).name.casefold() == "msedgewebview2.exe"})
        require(len(allowed) <= 128, "owned UIA process budget")
        p = subprocess.run([str(self.powershell), "-NoProfile", "-NonInteractive", "-File", str(self.helper),
                            "-Mode", "Inspect", "-Root", str(self.hwnd), "-Child", str(child.renderer),
                            "-OwnerPid", str(self.root.pid), "-ChildPid", str(child.process.pid),
                            "-Allowed", ",".join(f"{p.pid}:{p.born}" for p in allowed)],
                           cwd=self.out, env=self.env, capture_output=True, timeout=20)
        require(p.returncode == 0 and len(p.stdout) <= 65536, "bounded renderer UIA failed")
        data = json.loads(p.stdout.decode("utf-8-sig"))
        check_uia(data, child, required)
        same_child(child, self.n.child(self.hwnd, self.root, True))
        return data

    def canonical(self, required=SHELL):
        self.check_root(self.hwnd)
        child = self.n.child(self.hwnd, self.root, True)
        if self.first:
            same_child(self.first, child)
        data = self.uia(child, required)
        self.check_root(self.hwnd)
        return child, data

    def concealed(self, target):
        self.check_root(target)
        same_child(self.first, self.n.child(self.hwnd, self.root, False))
        return target

    def modal(self):
        target = self.d.u.GetForegroundWindow()
        rows = [r for r in self.d.enumerate(self.root.pid) if r["hwnd"] == target
                and r["title"] == "New literature item" and r["class"] == "Zed::Window"]
        require(len(rows) == 1 and self.n.owner_chain(target, self.hwnd, self.root.pid),
                "not the exact native owned New dialog")
        return self.concealed(target)

    def capture(self, name, hwnd, child, phrases=()):
        from PIL import ImageGrab
        self.check_root(hwnd)
        rect = self.d.rect(hwnd)
        w, h = rect[2]-rect[0], rect[3]-rect[1]
        require(100 <= w <= 7680 and 100 <= h <= 4320 and w*h <= 24000000, "capture dimensions")
        self.n.cover_check(hwnd, rect, self.root, child)
        image = ImageGrab.grab(bbox=rect, all_screens=True)
        self.check_root(hwnd)
        self.n.cover_check(hwnd, rect, self.root, child)
        require(image.size == (w, h) and image.getcolors(maxcolors=2) is None, "blank/invalid pixels")
        path = self.out / (name + ".png")
        image.save(path); self.artifact(path)
        if phrases:
            p = subprocess.run([str(self.powershell), "-NoProfile", "-NonInteractive", "-File",
                                str(Path(__file__).with_name("windows-ui-ocr.ps1")), "-Image", str(path)],
                               cwd=self.out, env=self.env, capture_output=True, timeout=45)
            require(p.returncode == 0 and len(p.stdout) <= 1000000, "native English OCR failed")
            data = json.loads(p.stdout.decode("utf-8-sig"))
            require(data.get("engine") == "Windows.Media.Ocr/en-US" and all(
                self.old["word_matches"](data, phrase) for phrase in phrases), "expected native visible text absent")
        self.check_root(hwnd)
        if child:
            same_child(child, self.n.child(self.hwnd, self.root, True))
        else:
            same_child(self.first, self.n.child(self.hwnd, self.root, False))

    def record(self, name, **data):
        self.report["stages"].append({"stage": name, "passed": True, **data})
        self.save()

    def save(self):
        (self.out / "report.json").write_text(json.dumps(self.report, indent=2), encoding="utf-8")

    def run(self):
        self.seed(); self.start()
        self.first, data = self.wait("Wait for shared shell and both seeded literature rows.", self.canonical)
        self.capture("01-shell", self.hwnd, self.first)
        self.record("physical-shell", container=self.first.container, renderer=self.first.renderer,
                    runtime_pid=self.first.process.pid, runtime_created=self.first.process.born,
                    runtime_image=Path(self.first.process.image).name, uia=data)
        modal = self.wait("Open File > New literature item. Do not write anything.", self.modal)
        self.capture("02-owned-modal", modal, None, MODAL); self.record("owned-modal", hwnd=modal)
        child, data = self.wait("Click Cancel. Wait for the identical shared shell to return.", self.canonical)
        self.capture("03-after-cancel", self.hwnd, child); self.record("same-child-after-cancel", uia=data)
        child, data = self.wait("Select Cedar Native Study. Leave its fixture attachment visible.",
                                lambda: self.canonical(SHELL + (ATTACHMENT,)))
        self.capture("04-attachment", self.hwnd, child); self.record("actual-attachment", uia=data)
        self.wait("Open fixture-reader.md in the native reader; leave the rendered page visible.",
                  lambda: self.concealed(self.hwnd))
        for attempt in range(1, 5):
            try:
                self.capture(f"05-native-reader-{attempt}", self.hwnd, None, READER)
                break
            except RuntimeError as exc:
                if str(exc) != "expected native visible text absent" or attempt == 4:
                    raise
                self.concealed(self.hwnd)
                time.sleep(.35)
        self.record("native-reader")
        child, data = self.wait("Right-click the fixture-reader.md tab and choose Close.",
                                self.canonical)
        self.capture("06-reader-return", self.hwnd, child); self.record("same-child-after-reader", uia=data)
        print("Close the disposable Litshop window normally.", flush=True)
        require(self.proc.wait(timeout=self.args.timeout) == 0, "candidate did not exit normally")
        deadline = time.monotonic() + self.args.timeout
        while time.monotonic() < deadline:
            parents = self.n.inventory()
            live = []
            for p in self.observed_runtime.values():
                if p.pid in parents:
                    row = self.n.process(p.pid, parents[p.pid])
                    # Access failure is not evidence that a process has exited.
                    if row is None or row.born == p.born:
                        live.append(p.pid)
            if not live:
                break
            time.sleep(.25)
        else:
            raise RuntimeError("same owned runtime process did not exit")
        require(set(self.cli_run("list").splitlines()) == set(self.initial_list.splitlines())
                and self.digest(self.seed_file) == self.seed_hash
                and self.attachment_witness() == self.initial_attachment,
                "fixture rows or physical attachment changed")
        self.record("normal-close-and-fixture-readback", attachment=self.initial_attachment,
                    observed_runtime_processes=len(self.observed_runtime))
        self.report["passed"] = True
        self.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--dedicated-offline-disposable-account", action="store_true")
    args = parser.parse_args()
    require(sys.platform == "win32", "requires actual Windows desktop; no Linux acceptance")
    require(args.dedicated_offline_disposable_account, "explicit dedicated offline disposable account required")
    require(30 <= args.timeout <= 600, "timeout outside bounded operator gate")
    require(len(args.source_commit) == 40 and all(c in "0123456789abcdef" for c in args.source_commit),
            "source commit must be full lowercase SHA")
    gate = Gate(args)
    try:
        gate.run()
    except Exception:
        # No arbitrary process termination or filesystem cleanup. Explicit operator owns desktop.
        gate.report["passed"] = False
        gate.report["failure"] = "physical proof incomplete; inspect staged fixture locally"
        gate.save()
        print("FAIL: close the launched test window normally; retain fixture evidence.", file=sys.stderr)
        raise
    finally:
        for f in gate.logs:
            f.close()


if __name__ == "__main__":
    main()
