#!/usr/bin/env python3
"""Explicit, local fortls diagnostic capability probe (not a production launcher).

Only a previously owner-reviewed, absolute executable and exact launcher digest
are accepted. A fresh synthetic workspace and stripped environment are used.
This is NOT OS confinement or dependency authenticity verification.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import select
import stat
import subprocess
import tempfile
import time

MAX_HEADER = 8192
MAX_BODY = 4 * 1024 * 1024
MAX_FRAMES = 256
OPEN_TEXT = "program probe\n  implicit none\n  integer :: item\n  integer :: item\nend program probe\n"
EDIT_TEXT = OPEN_TEXT.replace("integer :: item\nend", "integer :: next\nend")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def launcher_witness(path):
    if not path.is_absolute() or path.resolve(strict=True) != path:
        raise ValueError("Select an exact canonical absolute fortls executable")
    with path.open("rb") as f:
        before = os.fstat(f.fileno())
        if not stat.S_ISREG(before.st_mode) or not os.access(path, os.X_OK):
            raise ValueError("Selected fortls is not an executable regular file")
        digest = hashlib.file_digest(f, "sha256").hexdigest()
        after = os.fstat(f.fileno())
        current = path.stat()
    def identity(s):
        return (s.st_dev, s.st_ino, s.st_mode, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
    if identity(before) != identity(after) or identity(after) != identity(current):
        raise RuntimeError("Selected launcher changed while hashing")
    return identity(after), digest


class Wire:
    def __init__(self, child, uri):
        self.child = child
        self.uri = uri
        self.buffer = bytearray()
        self.frames = 0
        self.report = []
        self.stage = "initialize"
        self.current_version = None
        self.responses = {}
        self.pending = {}
        self.next_id = 1
        self.deadline = time.monotonic() + 90

    def send(self, message):
        body = json.dumps({"jsonrpc": "2.0", **message}, separators=(",", ":")).encode()
        packet = b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body
        fd = self.child.stdin.fileno()
        end = min(time.monotonic() + 3, self.deadline)
        while packet:
            remaining = end - time.monotonic()
            if remaining <= 0 or not select.select([], [fd], [], remaining)[1]:
                raise TimeoutError("Timed out writing LSP frame")
            n = os.write(fd, packet)
            packet = packet[n:]

    def notify(self, method, params=None):
        self.send({"method": method, **({"params": params} if params is not None else {})})

    def request(self, method, params=None):
        i = self.next_id
        self.next_id += 1
        self.pending[i] = (method, self.current_version)
        self.send({"id": i, "method": method, **({"params": params} if params is not None else {})})
        return i

    def read_one(self, end):
        end = min(end, self.deadline)
        while True:
            split = self.buffer.find(b"\r\n\r\n")
            if split >= 0:
                if split > MAX_HEADER:
                    raise ValueError("Oversized LSP header")
                lines = bytes(self.buffer[:split]).split(b"\r\n")
                lengths = [line.partition(b":")[2].strip() for line in lines
                           if line.partition(b":")[0].lower() == b"content-length"]
                if len(lengths) != 1 or not lengths[0].isdigit():
                    raise ValueError("Invalid LSP Content-Length")
                size = int(lengths[0])
                if not 0 < size <= MAX_BODY:
                    raise ValueError("Oversized LSP body")
                finish = split + 4 + size
                if len(self.buffer) >= finish:
                    m = json.loads(bytes(self.buffer[split + 4:finish]))
                    del self.buffer[:finish]
                    self.frames += 1
                    if self.frames > MAX_FRAMES:
                        raise ValueError("LSP frame budget exceeded")
                    if not isinstance(m, dict) or m.get("jsonrpc") != "2.0":
                        raise ValueError("Malformed JSON-RPC message")
                    return m
            elif len(self.buffer) > MAX_HEADER:
                raise ValueError("Oversized LSP header")
            remaining = end - time.monotonic()
            if remaining <= 0 or not select.select([self.child.stdout], [], [], remaining)[0]:
                return None
            chunk = os.read(self.child.stdout.fileno(), 65536)
            if not chunk:
                raise EOFError("LSP server closed stdout unexpectedly")
            self.buffer.extend(chunk)

    def process(self, message):
        method = message.get("method")
        if isinstance(method, str) and "id" in message:
            # No filesystem, configuration, applyEdit, command, etc.
            self.send({"id": message["id"], "error": {"code": -32601, "message": "Probe method unavailable"}})
            self.report.append({"stage_received": self.stage, "event": "server_request_denied"})
        elif method == "textDocument/publishDiagnostics":
            p = message.get("params")
            if not isinstance(p, dict) or p.get("uri") != self.uri:
                self.report.append({"stage_received": self.stage, "event": "foreign_push_ignored"})
                return
            rows = p.get("diagnostics")
            version = p.get("version")
            valid_version = type(version) is int and 1 <= version <= 2**31 - 1
            state = ("unversioned" if version is None else "invalid_version") if not valid_version else (
                "exact_current_version" if version == self.current_version else "stale_or_unexpected_version")
            self.report.append({"stage_received": self.stage, "event": "push",
                                "version_field_present": "version" in p,
                                "wire_version": version if valid_version else None,
                                "host_version_at_receive": self.current_version,
                                "diagnostic_count": len(rows) if isinstance(rows, list) else None,
                                "version_disposition": state})
        elif method is None and "id" in message:
            i = message["id"]
            if type(i) is not int or i not in self.pending:
                raise ValueError("Unexpected response id")
            name, requested_version = self.pending.pop(i)
            result = message.get("result")
            if name == "textDocument/diagnostic":
                rows = result.get("items") if isinstance(result, dict) else None
                kind = result.get("kind") if isinstance(result, dict) else None
                error = message.get("error")
                self.report.append({"stage_received": self.stage, "event": "pull",
                                    "request_id": i, "requested_version": requested_version,
                                    "host_version_at_receive": self.current_version,
                                    "report_kind": kind if kind in ("full", "unchanged") else None,
                                    "diagnostic_count": len(rows) if isinstance(rows, list) else None,
                                    "error_code": error.get("code") if isinstance(error, dict) and type(error.get("code")) is int else None,
                                    "request_still_current": requested_version == self.current_version})
            self.responses[i] = message

    def response(self, i, timeout=15):
        end = min(time.monotonic() + timeout, self.deadline)
        while i not in self.responses:
            message = self.read_one(end)
            if message is None:
                raise TimeoutError("No exact LSP response for request " + str(i))
            self.process(message)
        return self.responses.pop(i)

    def observe(self, seconds):
        end = min(time.monotonic() + seconds, self.deadline)
        while True:
            message = self.read_one(end)
            if message is None:
                return
            self.process(message)


def probe(path, expected, seconds):
    witness = launcher_witness(path)
    if witness[1] != expected:
        raise ValueError("Launcher SHA-256 does not match selected review")
    with tempfile.TemporaryDirectory(prefix="litshop-fortls-probe-") as directory:
        root = Path(directory).resolve(strict=True)
        workspace = root / "workspace"
        workspace.mkdir()
        home, tmp, config, cache, data = (root / k for k in ("home", "tmp", "config", "cache", "data"))
        for d in (home, tmp, config, cache, data):
            d.mkdir()
        source = workspace / "probe.f90"
        source.write_bytes(OPEN_TEXT.encode())
        uri = source.as_uri()
        env = {"HOME": str(home), "TMPDIR": str(tmp), "XDG_CONFIG_HOME": str(config),
               "XDG_CACHE_HOME": str(cache), "XDG_DATA_HOME": str(data),
               "PATH": str(path.parent) + ":/usr/bin:/bin", "LANG": "C.UTF-8",
               "PYTHONNOUSERSITE": "1", "PYTHONDONTWRITEBYTECODE": "1", "PYTHONUNBUFFERED": "1"}
        if launcher_witness(path) != witness:
            raise RuntimeError("Selected launcher changed before spawn")
        child = subprocess.Popen([str(path), "--disable_autoupdate"], cwd=workspace, env=env,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                 start_new_session=True, bufsize=0)
        try:
            os.set_blocking(child.stdin.fileno(), False)
            wire = Wire(child, uri)
            init = wire.response(wire.request("initialize", {
                "processId": None, "clientInfo": {"name": "litshop-fortls-probe"},
                "rootUri": workspace.as_uri(),
                "capabilities": {"general": {"positionEncodings": ["utf-16"]},
                    "textDocument": {
                        "synchronization": {"dynamicRegistration": False, "didSave": True},
                        "publishDiagnostics": {"versionSupport": True},
                        "diagnostic": {"dynamicRegistration": False, "relatedDocumentSupport": False}}}}))
            caps = init.get("result", {}).get("capabilities")
            if not isinstance(caps, dict):
                raise ValueError("No actual initialize capabilities")
            sync = caps.get("textDocumentSync")
            if type(sync) is int:
                change, open_close, save = sync, sync != 0, None
            elif isinstance(sync, dict):
                change, open_close, save = sync.get("change"), sync.get("openClose") is True, sync.get("save")
            else:
                change, open_close, save = None, False, None
            pull = isinstance(caps.get("diagnosticProvider"), dict)
            save_supported = save is True or isinstance(save, dict)
            save_text = isinstance(save, dict) and save.get("includeText") is True
            if caps.get("positionEncoding", "utf-16") != "utf-16" or not open_close or type(change) is not int or change not in (1, 2):
                raise ValueError("Actual server does not negotiate required UTF-16 open/change")
            wire.notify("initialized", {})

            def collect(stage):
                wire.stage = stage
                wire.observe(seconds)
                if pull:
                    wire.response(wire.request("textDocument/diagnostic", {"textDocument": {"uri": uri}}))
                wire.report.append({"stage_received": stage, "event": "observation_window_closed",
                                    "host_version": wire.current_version,
                                    "disk_sha256": sha(source.read_bytes())})

            wire.stage = "open"
            wire.current_version = 1
            wire.notify("textDocument/didOpen", {"textDocument": {
                "uri": uri, "languageId": "fortran", "version": 1, "text": OPEN_TEXT}})
            collect("open")

            wire.stage = "unsaved_change"
            wire.current_version = 2
            content = {"text": EDIT_TEXT}
            if change == 2:
                # All ASCII, complete previous source including trailing LF.
                content["range"] = {"start": {"line": 0, "character": 0},
                                    "end": {"line": OPEN_TEXT.count("\n"), "character": 0}}
            wire.notify("textDocument/didChange", {"textDocument": {"uri": uri, "version": 2},
                                                   "contentChanges": [content]})
            collect("unsaved_change")
            if source.read_bytes() != OPEN_TEXT.encode():
                raise ValueError("Dirty buffer stage unexpectedly changed original fixture file")

            wire.stage = "save"
            source.write_bytes(EDIT_TEXT.encode())
            if save_supported:
                params = {"textDocument": {"uri": uri}}
                if save_text:
                    params["text"] = EDIT_TEXT
                wire.notify("textDocument/didSave", params)
            else:
                wire.report.append({"stage_received": "save", "event": "didSave_not_advertised"})
            collect("save")
            if source.read_bytes() != EDIT_TEXT.encode():
                raise ValueError("Saved fixture file unexpectedly changed")

            wire.stage = "close"
            wire.current_version = None
            wire.notify("textDocument/didClose", {"textDocument": {"uri": uri}})
            reply = wire.response(wire.request("shutdown"))
            if "result" not in reply or reply["result"] is not None:
                raise ValueError("Server shutdown not acknowledged")
            wire.notify("exit")
            child.stdin.close()
            if child.wait(timeout=10) != 0:
                raise ValueError("Server did not exit successfully")
            print(json.dumps({"fixture": "fortls-diagnostic-capabilities", "launcher_sha256": expected,
                              "negotiated": {"position_encoding": "utf-16", "open_close": open_close,
                                             "change": change, "did_save": save_supported, "save_include_text": save_text,
                                             "pull_diagnostics": pull},
                              "note": "stage_received is observational, never a document-version proof",
                              "events": wire.report}, indent=2))
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True, help="owner-reviewed canonical fortls launcher")
    parser.add_argument("--sha256", required=True, help="reviewed exact launcher digest")
    parser.add_argument("--observe-seconds", type=float, default=2, help="bounded stage observation window (1–8 seconds)")
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("This controlled pipe fixture currently requires POSIX")
    if not re.fullmatch("[0-9a-f]{64}", args.sha256) or not 1 <= args.observe_seconds <= 8:
        parser.error("Expected lowercase SHA-256 and observation duration 1–8")
    probe(args.server, args.sha256, args.observe_seconds)


if __name__ == "__main__":
    main()
