#!/usr/bin/env python3
"""Native Windows visual acceptance gate for the *exact* executable.

This test is destructive only to its freshly created fixture. It never
targets existing libraries or processes. Requires a dedicated interactive
Windows desktop with an unlocked visible GUI, Pillow, and native English OCR.
A missing desktop or OCR capability is failure, not a skipped/pass condition.
"""
import argparse
import ctypes as C
from ctypes import wintypes as W
import hashlib
import json
import os
import runpy
from pathlib import Path
import subprocess
import sys
import time
import uuid

STAGES = ("startup", "initial_search", "add", "save", "reopen", "persisted_search")
TITLES = {"seed_title": "Cedar Study", "distractor_title": "Maple Report", "added_title": "Willow Evidence"}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def normalized(s):
    return " ".join(s.casefold().split())


def word_matches(ocr, phrase, region=None):
    """Exact consecutive words in one recognized line, return screen-local boxes."""
    needle = normalized(phrase).split()
    out = []
    for line in ocr.get("lines", []):
        words = line["words"]
        for i in range(len(words) - len(needle) + 1):
            subset = words[i:i + len(needle)]
            if [normalized(w["text"]) for w in subset] != needle:
                continue
            x = min(w["x"] for w in subset)
            y = min(w["y"] for w in subset)
            right = max(w["x"] + w["w"] for w in subset)
            bottom = max(w["y"] + w["h"] for w in subset)
            box = (x, y, right, bottom)
            if region is None or (region[0] <= x < right <= region[2]
                                  and region[1] <= y < bottom <= region[3]):
                out.append(box)
    return out


class Desktop:
    def __init__(self):
        self.u = C.WinDLL("user32", use_last_error=True)
        self.k = C.WinDLL("kernel32", use_last_error=True)
        u, k = self.u, self.k
        bindings = [
            ("SetProcessDpiAwarenessContext", [W.HANDLE], W.BOOL),
            ("OpenInputDesktop", [W.DWORD, W.BOOL, W.DWORD], W.HANDLE),
            ("GetThreadDesktop", [W.DWORD], W.HANDLE),
            ("GetUserObjectInformationW", [W.HANDLE, C.c_int, C.c_void_p, W.DWORD, C.POINTER(W.DWORD)], W.BOOL),
            ("CloseDesktop", [W.HANDLE], W.BOOL),
            ("GetForegroundWindow", [], W.HWND),
            ("GetWindowThreadProcessId", [W.HWND, C.POINTER(W.DWORD)], W.DWORD),
            ("GetWindowTextW", [W.HWND, W.LPWSTR, C.c_int], C.c_int),
            ("GetClassNameW", [W.HWND, W.LPWSTR, C.c_int], C.c_int),
            ("IsWindowVisible", [W.HWND], W.BOOL),
            ("IsIconic", [W.HWND], W.BOOL),
            ("GetClientRect", [W.HWND, C.POINTER(W.RECT)], W.BOOL),
            ("ClientToScreen", [W.HWND, C.POINTER(W.POINT)], W.BOOL),
            ("GetDpiForWindow", [W.HWND], W.UINT),
            ("ShowWindow", [W.HWND, C.c_int], W.BOOL),
            ("GetSystemMetrics", [C.c_int], C.c_int),
            ("SetForegroundWindow", [W.HWND], W.BOOL),
            ("WindowFromPoint", [W.POINT], W.HWND),
            ("SetCursorPos", [C.c_int, C.c_int], W.BOOL),
            ("SendMessageTimeoutW", [W.HWND, W.UINT, W.WPARAM, W.LPARAM, W.UINT, W.UINT, C.POINTER(C.c_size_t)], W.LPARAM),
            ("PostMessageW", [W.HWND, W.UINT, W.WPARAM, W.LPARAM], W.BOOL),
        ]
        for name, args, result in bindings:
            f = getattr(u, name); f.argtypes = args; f.restype = result
        k.GetCurrentThreadId.argtypes = []; k.GetCurrentThreadId.restype = W.DWORD
        k.ProcessIdToSessionId.argtypes = [W.DWORD, C.POINTER(W.DWORD)]
        k.ProcessIdToSessionId.restype = W.BOOL
        require(u.SetProcessDpiAwarenessContext(W.HANDLE(-4)), "cannot set per-monitor DPI awareness")
        self.session = W.DWORD()
        require(k.ProcessIdToSessionId(os.getpid(), C.byref(self.session)) and self.session.value != 0,
                "Session 0 or no interactive Windows session")
        self.check_desktop()
        # Correct x64 pointer-size alignment of INPUT/union, ctypes lays it out.
        class MOUSE(C.Structure):
            _fields_ = [("dx", W.LONG), ("dy", W.LONG), ("data", W.DWORD),
                        ("flags", W.DWORD), ("time", W.DWORD), ("extra", C.c_size_t)]
        class KEY(C.Structure):
            _fields_ = [("vk", W.WORD), ("scan", W.WORD), ("flags", W.DWORD),
                        ("time", W.DWORD), ("extra", C.c_size_t)]
        class HARDWARE(C.Structure):
            _fields_ = [("msg", W.DWORD), ("low", W.WORD), ("high", W.WORD)]
        class UNION(C.Union):
            _fields_ = [("mouse", MOUSE), ("key", KEY), ("hardware", HARDWARE)]
        class INPUT(C.Structure):
            _anonymous_ = ("value",)
            _fields_ = [("type", W.DWORD), ("value", UNION)]
        self.INPUT, self.MOUSE, self.KEY = INPUT, MOUSE, KEY
        u.SendInput.argtypes = [W.UINT, C.POINTER(INPUT), C.c_int]
        u.SendInput.restype = W.UINT

    def desktop_name(self, handle):
        name = C.create_unicode_buffer(256)
        needed = W.DWORD()
        require(handle and self.u.GetUserObjectInformationW(
            handle, 2, name, C.sizeof(name), C.byref(needed)), "cannot identify Windows desktop")
        return name.value

    def check_desktop(self):
        # Locked/sign-in/secure desktop is not a usable native GUI test.
        h = self.u.OpenInputDesktop(0, False, 0x1)
        require(h, "input desktop unavailable (locked, headless, or insufficient access)")
        try:
            active = self.desktop_name(h)
            current = self.desktop_name(self.u.GetThreadDesktop(self.k.GetCurrentThreadId()))
            require(active.casefold() == "default" and current.casefold() == "default",
                    f"not the interactive Default desktop: {active}/{current}")
        finally:
            self.u.CloseDesktop(h)

    def owner(self, hwnd):
        pid = W.DWORD()
        self.u.GetWindowThreadProcessId(hwnd, C.byref(pid))
        return pid.value

    def enumerate(self, pid):
        cb = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
        self.u.EnumWindows.argtypes = [cb, W.LPARAM]; self.u.EnumWindows.restype = W.BOOL
        rows = []
        @cb
        def collect(hwnd, _):
            if self.owner(hwnd) == pid and self.u.IsWindowVisible(hwnd):
                title, cls = C.create_unicode_buffer(512), C.create_unicode_buffer(256)
                self.u.GetWindowTextW(hwnd, title, len(title))
                self.u.GetClassNameW(hwnd, cls, len(cls))
                result = C.c_size_t()
                responsive = bool(self.u.SendMessageTimeoutW(hwnd, 0, 0, 0, 2, 1000, C.byref(result)))
                rows.append({"hwnd": int(hwnd), "title": title.value,
                             "class": cls.value, "responsive": responsive})
            return True
        require(self.u.EnumWindows(collect, 0), "EnumWindows failed")
        return rows

    def check(self, hwnd, pid):
        self.check_desktop()
        require(hwnd and self.u.GetForegroundWindow() == hwnd and self.owner(hwnd) == pid
                and self.u.IsWindowVisible(hwnd) and not self.u.IsIconic(hwnd),
                "test GUI is not the visible foreground window; refusing screenshot or input")
        require(not any(w["class"] == "#32770" or w["title"] == "Failed to launch"
                        for w in self.enumerate(pid)), "unexpected Windows dialog")

    def rect(self, hwnd):
        r, origin = W.RECT(), W.POINT(0, 0)
        require(self.u.GetClientRect(hwnd, C.byref(r)) and
                self.u.ClientToScreen(hwnd, C.byref(origin)), "cannot measure GUI client")
        return (origin.x, origin.y, origin.x + r.right, origin.y + r.bottom)

    def send(self, *events):
        arr = (self.INPUT * len(events))(*events)
        require(self.u.SendInput(len(arr), arr, C.sizeof(self.INPUT)) == len(arr),
                "Windows rejected native user input")

    def click(self, hwnd, pid, box):
        self.check(hwnd, pid)
        x0, y0, _, _ = self.rect(hwnd)
        x, y = int(x0 + (box[0] + box[2]) / 2), int(y0 + (box[1] + box[3]) / 2)
        require(self.owner(self.u.WindowFromPoint(W.POINT(x, y))) == pid,
                "click is not over the isolated application")
        require(self.u.SetCursorPos(x, y), "cannot move native pointer")
        self.check(hwnd, pid)
        a, b = self.INPUT(), self.INPUT()
        a.type = b.type = 0
        a.mouse.flags, b.mouse.flags = 0x0002, 0x0004
        self.send(a, b)
        time.sleep(.15)

    def type_text(self, hwnd, pid, text):
        self.check(hwnd, pid)
        require(text.isascii(), "fixture requires ASCII input")
        events = []
        for ch in text:
            a, b = self.INPUT(), self.INPUT()
            a.type = b.type = 1
            a.key.scan = b.key.scan = ord(ch)
            a.key.flags, b.key.flags = 0x0004, 0x0004 | 0x0002
            events.extend((a, b))
        self.send(*events)
        time.sleep(.15)


class Gate:
    def __init__(self, args):
        self.args = args
        self.exe = args.exe.resolve(strict=True)
        self.cli = args.cli.resolve(strict=True)
        self.out = args.out.resolve()
        self.out.mkdir(parents=True, exist_ok=False)
        self.run_id = uuid.uuid4().hex[:12]
        self.lib = self.out / ("ui-smoke-" + self.run_id)
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("LIT_")}
        for key, name in (("LOCALAPPDATA", "local"), ("APPDATA", "roaming"),
                          ("USERPROFILE", "profile"), ("HOME", "home")):
            path = self.out / name; path.mkdir()
            self.env[key] = str(path)
        self.env["LIT_LOCALE"] = "en-US"
        self.report = {"test": "native-windows-visible-ui-v1", "schema": 1, "passed": False,
                       "exe_sha256": digest(self.exe), "cli_sha256": digest(self.cli),
                       "platform": sys.platform, "windows": list(sys.getwindowsversion()),
                       "run_id": self.run_id, "library_name": self.lib.name,
                       "synthetic": TITLES, "stages": [], "artifacts": []}
        self.proc = None; self.hwnd = None; self.logs = []; self.frames = 0
        self.stage = None; self.artifact_bytes = 0

    def artifact(self, path):
        self.artifact_bytes += path.stat().st_size
        require(self.artifact_bytes <= 120 * 1024 * 1024 and len(self.report["artifacts"]) < 128,
                "native evidence packaging budget exceeded")
        entry = {"path": path.relative_to(self.out).as_posix(), "sha256": digest(path)}
        self.report["artifacts"].append(entry)
        return entry

    def begin(self, name):
        require(name == STAGES[len(self.report["stages"])], "out-of-order stage")
        self.stage = {"name": name, "passed": False, "screenshots": [], "observations": {}}
        self.report["stages"].append(self.stage)

    def complete(self, **observations):
        self.stage["observations"].update(observations)
        self.stage["passed"] = True

    def run_cli(self, label, *args):
        # Do this only when GUI isn't running; independent readback occurs
        # after a normal GUI close. Never add the GUI-created title from CLI.
        require(self.proc is None or self.proc.poll() is not None, "concurrent fixture CLI forbidden")
        p = subprocess.run([str(self.cli), "--library", str(self.lib), *args],
                           cwd=self.out, env=self.env, capture_output=True, timeout=60)
        for suffix, data in (("stdout", p.stdout), ("stderr", p.stderr)):
            path = self.out / f"{label}.{suffix}.log"; path.write_bytes(data); self.artifact(path)
        require(p.returncode == 0, f"fixture CLI {label} failed")
        return p.stdout.decode("utf-8", errors="strict")

    def start(self, label):
        stdout = (self.out / f"{label}.stdout.log").open("wb")
        stderr = (self.out / f"{label}.stderr.log").open("wb")
        self.logs.extend((stdout, stderr))
        self.proc = subprocess.Popen([str(self.exe), str(self.lib)], cwd=self.out, env=self.env,
                                     stdout=stdout, stderr=stderr)
        expected = "litshop · " + self.lib.name
        deadline = time.monotonic() + self.args.timeout
        while time.monotonic() < deadline:
            require(self.proc.poll() is None, f"GUI exited early: {self.proc.returncode}")
            rows = self.desktop.enumerate(self.proc.pid)
            require(not any(w["class"] == "#32770" or w["title"] == "Failed to launch"
                            for w in rows), "unexpected startup dialog")
            windows = [w for w in rows if w["title"] == expected and
                       w["class"] == "Zed::Window" and w["responsive"]]
            if len(windows) == 1:
                self.hwnd = windows[0]["hwnd"]
                self.desktop.u.ShowWindow(self.hwnd, 3)  # maximize isolated window
                self.desktop.u.SetForegroundWindow(self.hwnd)
                time.sleep(.3)
                self.desktop.check(self.hwnd, self.proc.pid)
                self.scale = self.desktop.u.GetDpiForWindow(self.hwnd) / 96
                r = self.desktop.rect(self.hwnd)
                require(self.scale > 0 and (r[2]-r[0])/self.scale >= 1280 and
                        (r[3]-r[1])/self.scale >= 720,
                        "dedicated desktop needs at least 1280x720 effective client area")
                return windows[0]
            time.sleep(.3)
        raise RuntimeError("no native responsive GPUI window")

    def capture(self):
        from PIL import ImageGrab
        self.desktop.check(self.hwnd, self.proc.pid)
        rect = self.desktop.rect(self.hwnd)
        # Capture only the app's client, and refuse off-screen/other-process corners.
        for x, y in ((rect[0]+2, rect[1]+2), (rect[2]-3, rect[1]+2),
                     (rect[0]+2, rect[3]-3), (rect[2]-3, rect[3]-3)):
            require(self.desktop.owner(self.desktop.u.WindowFromPoint(W.POINT(x,y))) == self.proc.pid,
                    "client capture is obscured or off-screen")
        self.frames += 1
        require(self.frames <= 52, "visual capture budget exceeded")
        name = f"{self.stage['name']}-{self.frames:03d}"
        img = self.out / f"{name}.png"
        image = ImageGrab.grab(bbox=rect, all_screens=True)
        self.desktop.check(self.hwnd, self.proc.pid)
        require(image.size == (rect[2]-rect[0], rect[3]-rect[1]), "screen capture size mismatch")
        require(image.getcolors(maxcolors=2) is None, "blank or insufficiently rendered screenshot")
        image.save(img)
        ocr = subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
                              str(Path(__file__).with_name("windows-ui-ocr.ps1")), "-Image", str(img)],
                             cwd=self.out, capture_output=True, timeout=45)
        self.stage["screenshots"].append(self.artifact(img))
        require(ocr.returncode == 0, "native English OCR failed: " +
                ocr.stderr.decode("utf-8", errors="replace")[:1000])
        data = json.loads(ocr.stdout.decode("utf-8-sig"))
        require(data.get("engine") == "Windows.Media.Ocr/en-US", "unverified OCR source")
        text = self.out / f"{name}.ocr.json"
        text.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
        self.artifact(text)
        self.width, self.height = image.size
        return data

    def wait_words(self, predicate, what):
        deadline = time.monotonic() + self.args.timeout
        while time.monotonic() < deadline:
            data = self.capture()
            if predicate(data):
                return data
            time.sleep(.3)
        raise RuntimeError("visible UI evidence not found: " + what)

    def find(self, phrase, region=None):
        data = self.wait_words(lambda d: len(word_matches(d, phrase, region)) == 1, phrase)
        return word_matches(data, phrase, region)[0]

    def click_words(self, phrase, region=None):
        self.desktop.click(self.hwnd, self.proc.pid, self.find(phrase, region))

    def title_region(self, data):
        # Only the center literature table, never the query field or inspector.
        left = 264 * self.scale
        right = self.width - 320 * self.scale
        headers = word_matches(data, "Title", (left, 60*self.scale, right, self.height))
        if len(headers) != 1:
            return None
        return (left, headers[0][3], right, self.height - 24*self.scale)

    def rows(self, data, require_titles, exclude=()):
        region = self.title_region(data)
        return bool(region and all(word_matches(data, s, region) for s in require_titles) and
                    all(not word_matches(data, s, region) for s in exclude))

    def search(self, query, expected, excluded):
        # Edit -> Advanced search gives a real labelled Search button. The
        # query field and result table are separately identified from pixels.
        top = (0, 0, self.width, 34*self.scale)
        self.click_words("Edit", top)
        self.click_words("Advanced search", (0, 0, self.width/2, 350*self.scale))
        self.click_words("Collapse")
        # The filter panel spans the entire workspace (not just the central
        # table). Use its visible heading as the input row anchor.
        heading = self.find("Search and filters", (64*self.scale, 70*self.scale,
                                                   self.width, 300*self.scale))
        input_band = (64*self.scale, heading[3], self.width, heading[3]+48*self.scale)
        self.click_words("Search library", input_band)
        self.desktop.type_text(self.hwnd, self.proc.pid, query)
        query_box = self.find(query, input_band)
        # Search button and editable input share this band; the heading and
        # title-table rows are outside it.
        self.click_words("Search", (query_box[2], query_box[1]-10*self.scale,
                                      self.width, query_box[3]+10*self.scale))
        self.wait_words(lambda d: self.rows(d, [expected], excluded), "filtered table row")
        # A second independent screen sample guards a transient search result.
        self.wait_words(lambda d: self.rows(d, [expected], excluded), "stable filtered row")

    def stop(self):
        self.desktop.check(self.hwnd, self.proc.pid)
        require(self.desktop.u.PostMessageW(self.hwnd, 0x0010, 0, 0), "WM_CLOSE failed")
        # No forced termination can satisfy successful close/save/reopen.
        require(self.proc.wait(timeout=30) == 0, "GUI did not exit cleanly")
        self.hwnd = None

    def run(self):
        # Exact side-by-side runtime bytes are part of the portable candidate.
        # This smoke does not exercise PDFium/MPV loading, so it cannot certify
        # their native rendering/playback or redistribution clearance.
        require(self.exe.parent == self.cli.parent, "GUI/CLI must share one runtime profile")
        runtime = runpy.run_path(str(Path(__file__).with_name("verify-windows-runtime.py")))
        self.report["runtime_profile"] = runtime["verify_profile"](self.exe.parent)
        self.desktop = Desktop()
        self.report["interactive_session_id"] = self.desktop.session.value
        self.run_cli("fixture-init", "init")
        self.run_cli("fixture-seed", "new", TITLES["seed_title"])
        self.run_cli("fixture-distractor", "new", TITLES["distractor_title"])
        self.begin("startup")
        window = self.start("first")
        self.wait_words(lambda d: self.rows(d, [TITLES["seed_title"], TITLES["distractor_title"]],
                                                   [TITLES["added_title"]]), "two distinct seed rows")
        time.sleep(1)
        self.wait_words(lambda d: self.rows(d, [TITLES["seed_title"], TITLES["distractor_title"]]),
                        "stable startup table")
        self.complete(window=window, rows=2)
        self.begin("initial_search")
        self.search("Cedar", TITLES["seed_title"], [TITLES["distractor_title"]])
        self.complete(query="Cedar", found=TITLES["seed_title"], excluded=TITLES["distractor_title"])
        self.begin("add")
        self.click_words("All", (264*self.scale, 100*self.scale, self.width-320*self.scale, 330*self.scale))  # clear search in filter panel
        self.wait_words(lambda d: self.rows(d, [TITLES["seed_title"], TITLES["distractor_title"]]),
                        "restored unfiltered table")
        self.click_words("File", (0, 0, self.width, 34*self.scale))
        self.click_words("New literature item", (0, 0, self.width/2, 350*self.scale))
        self.click_words("Enter literature title")
        self.desktop.type_text(self.hwnd, self.proc.pid, TITLES["added_title"])
        self.wait_words(lambda d: bool(word_matches(d, TITLES["added_title"], (64*self.scale, 70*self.scale, self.width, 190*self.scale))) and
                        self.rows(d, [TITLES["seed_title"], TITLES["distractor_title"]], [TITLES["added_title"]]), "unsaved new-item form")
        self.complete(entered=TITLES["added_title"])
        self.begin("save")
        self.click_words("Create")
        self.wait_words(lambda d: self.rows(d, [TITLES["seed_title"], TITLES["distractor_title"],
                                                   TITLES["added_title"]]), "created row in visible table")
        self.stop()
        rows = self.run_cli("persisted-list", "list")
        actual = [line.split("\t", 1)[1] for line in rows.splitlines() if "\t" in line]
        require(sorted(actual) == sorted(TITLES.values()), "durable saved fixture differs from expected")
        self.complete(created=TITLES["added_title"], persisted_count=3, clean_exit=True)
        self.begin("reopen")
        window = self.start("second")
        self.wait_words(lambda d: self.rows(d, list(TITLES.values())), "three persisted rows after reopen")
        self.complete(window=window, rows=3)
        self.begin("persisted_search")
        self.search("Willow", TITLES["added_title"], [TITLES["seed_title"], TITLES["distractor_title"]])
        self.stop()
        self.complete(query="Willow", found=TITLES["added_title"],
                      excluded=[TITLES["seed_title"], TITLES["distractor_title"]], clean_exit=True)
        require(digest(self.exe) == self.report["exe_sha256"] and digest(self.cli) == self.report["cli_sha256"],
                "GUI or CLI executable changed during run")
        require(runtime["verify_profile"](self.exe.parent) == self.report["runtime_profile"],
                "pinned runtime profile changed during native UI run")
        self.report["passed"] = True

    def finish(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill(); self.proc.wait(timeout=10)
        for stream in self.logs:
            stream.close()
            self.artifact(Path(stream.name))
        (self.out / "ui-smoke.json").write_text(json.dumps(self.report, ensure_ascii=False, indent=2),
                                               encoding="utf-8")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--exe", required=True, type=Path)
    p.add_argument("--cli", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--timeout", default=60, type=int)
    p.add_argument("--dedicated-desktop", action="store_true",
                   help="confirm this isolated runner may receive real mouse/keyboard input")
    args = p.parse_args()
    if sys.platform != "win32":
        p.error("native Windows required; no Linux/cross-run evidence")
    if not args.dedicated_desktop:
        p.error("a dedicated interactive Windows desktop is required")
    if not 10 <= args.timeout <= 180:
        p.error("timeout must be 10..180")
    gate = Gate(args)
    try:
        gate.run()
    except Exception as exc:
        gate.report["error"] = str(exc)
    finally:
        gate.finish()
    print(json.dumps({k: v for k, v in gate.report.items() if k != "artifacts"}, ensure_ascii=False))
    return 0 if gate.report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
