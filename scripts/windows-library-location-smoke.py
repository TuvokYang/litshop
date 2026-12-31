#!/usr/bin/env python3
"""Native Windows regression: compact library configuration closes without
minimizing its owner. Uses only a disposable test library and rejects Apply
with an empty path; never saves a user preference or migrates an existing lib.
Requires the dedicated interactive test desktop from windows-visible-ui-smoke.
"""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
from pathlib import Path
import runpy
import sys
import time

base = runpy.run_path(str(Path(__file__).with_name("windows-visible-ui-smoke.py")))
Gate, Desktop, require = base["Gate"], base["Desktop"], base["require"]
word_matches = base["word_matches"]


def wait_for(timeout, predicate, description):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = predicate()
        if result:
            return result
        time.sleep(.1)
    raise RuntimeError(description)


def run(gate):
    gate.desktop = Desktop()
    u = gate.desktop.u
    for name, args, result in (
        ("IsWindow", [W.HWND], W.BOOL),
        ("IsWindowEnabled", [W.HWND], W.BOOL),
        ("IsZoomed", [W.HWND], W.BOOL),
        ("GetWindow", [W.HWND, W.UINT], W.HWND),
    ):
        method = getattr(u, name)
        method.argtypes, method.restype = args, result
    gate.run_cli("fixture-init", "init")
    gate.run_cli("fixture-seed", "new", "Library location smoke")
    gate.start("library-dialog")
    owner = gate.hwnd
    pid = gate.proc.pid
    expected_rect = gate.desktop.rect(owner)
    expected_zoom = bool(u.IsZoomed(owner))
    for action in ("cancel", "apply_empty", "caption_close"):
        stage = {"name": action, "passed": False, "screenshots": [], "observations": {}}
        gate.stage = stage
        gate.report["stages"].append(stage)
        gate.hwnd = owner
        gate.scale = u.GetDpiForWindow(owner) / 96
        gate.capture()
        gate.click_words("File", (0, 0, gate.width, 70 * gate.scale))
        gate.click_words("Library configuration", (0, 0, gate.width / 2, 400 * gate.scale))
        def owned_child():
            rows = gate.desktop.enumerate(pid)
            return next((w["hwnd"] for w in rows
                         if w["title"] == "Library configuration"
                         and w["responsive"]
                         and u.GetWindow(w["hwnd"], 4) == owner
                         and u.GetForegroundWindow() == w["hwnd"]), None)
        child = wait_for(gate.args.timeout, owned_child, "owned dialog did not open")
        require(not u.IsWindowEnabled(owner), "owner was not modal-disabled")
        gate.hwnd = child
        gate.scale = u.GetDpiForWindow(child) / 96
        data = gate.wait_words(lambda d: bool(word_matches(d, "Apply")) and
                               bool(word_matches(d, "Cancel")), "Apply and Cancel")
        require(not word_matches(data, "Select"), "redundant Select button remains")
        require(gate.height / gate.scale <= 205, "dialog has excessive vertical space")
        apply, cancel = word_matches(data, "Apply"), word_matches(data, "Cancel")
        require(len(apply) == len(cancel) == 1, "duplicate action")
        require(abs((apply[0][1] + apply[0][3]) - (cancel[0][1] + cancel[0][3])) <= 8 * gate.scale,
                "action labels are not aligned")
        require(apply[0][0] > gate.width * .65 and cancel[0][0] > gate.width * .65
                and gate.height - max(apply[0][3], cancel[0][3]) <= 45 * gate.scale,
                "actions not in lower-right footer")
        if action == "caption_close":
            # Real mouse click on the caption close control, not a synthetic
            # WM_CLOSE that would miss a broken non-client hitbox.
            gate.desktop.click(child, pid, (gate.width - 42 * gate.scale, 8 * gate.scale,
                                            gate.width - 4 * gate.scale, 38 * gate.scale))
        else:
            gate.desktop.click(child, pid, cancel[0] if action == "cancel" else apply[0])
        wait_for(gate.args.timeout, lambda: not u.IsWindow(child), "child still open")
        wait_for(gate.args.timeout, lambda: u.IsWindow(owner) and u.IsWindowEnabled(owner)
                 and u.IsWindowVisible(owner) and not u.IsIconic(owner)
                 and u.GetForegroundWindow() == owner, "owner minimized, disabled or not foreground")
        require(gate.desktop.rect(owner) == expected_rect and bool(u.IsZoomed(owner)) == expected_zoom,
                "owner position or maximized state changed")
        gate.hwnd = owner
        gate.scale = u.GetDpiForWindow(owner) / 96
        gate.capture()
        gate.complete(owner_visible=True, owner_enabled=True, owner_minimized=False,
                      owner_maximized=expected_zoom, same_rect=True)
    gate.stop()
    require("Library location smoke" in gate.run_cli("fixture-unchanged", "list"),
            "fixture changed unexpectedly")
    gate.report["passed"] = True


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--cli", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--timeout", type=int, default=60)
    p.add_argument("--dedicated-desktop", action="store_true")
    args = p.parse_args()
    if sys.platform != "win32" or not args.dedicated_desktop:
        p.error("dedicated interactive Windows desktop required")
    gate = Gate(args)
    gate.report["test"] = "native-windows-library-location-v1"
    try:
        run(gate)
    except Exception as exc:
        gate.report["error"] = str(exc)
    finally:
        gate.finish()
    print(json.dumps(gate.report, ensure_ascii=False))
    return 0 if gate.report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
