#!/usr/bin/env python3
"""Controlled test-only peer: real stdio, intentionally quiet or half-framed."""
import json
import signal
import sys
import time
from pathlib import Path

signal.alarm(12)
mode = sys.argv[1]
assert mode in ("normal", "half-header", "half-body", "startup-half", "cancelled-ready")
OLD = "int before = 1;\n"
NEW = "int after = 2;\n"


def recv(method):
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        assert line.endswith(b"\r\n"), line
        if line == b"\r\n":
            break
        key, value = line.split(b":", 1)
        assert key.lower() == b"content-length" and length is None
        length = int(value.strip())
    assert length is not None and 0 < length < 100000
    msg = json.loads(sys.stdin.buffer.read(length))
    assert msg["method"] == method, (method, msg)
    return msg


def send(msg):
    body = json.dumps({"jsonrpc": "2.0", **msg}).encode()
    packet = b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body
    for offset in range(0, len(packet), 11):
        sys.stdout.buffer.write(packet[offset:offset + 11])
        sys.stdout.buffer.flush()


def stall(data):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
    Path("partial-ready").write_text("partial frame actually written\n")
    while True:
        time.sleep(0.05)


init = recv("initialize")
assert init["params"]["initializationOptions"] == {"fixture": True}
if mode == "startup-half":
    stall(b"Content-Length: 100\r\n\r\n{\"jsonrpc\":")
send({"id": init["id"], "result": {"capabilities": {"textDocumentSync": {"openClose": True, "change": 1}}}})
recv("initialized")
if mode == "cancelled-ready":
    Path("initialized-ready").write_text("actual initialized peer\n")
opened = recv("textDocument/didOpen")["params"]["textDocument"]
assert opened["languageId"] == "cpp"
assert opened["text"] == OLD
if mode == "cancelled-ready":
    Path("opened-after-cancel").write_text("unexpected stale didOpen\n")
    while True:
        time.sleep(0.05)
if mode == "half-header":
    stall(b"Content-Len")
if mode == "half-body":
    stall(b"Content-Length: 100\r\n\r\n{\"jsonrpc\":")
# A quiet peer emits nothing after didOpen until a real latest edit arrives.
change = recv("textDocument/didChange")["params"]
assert change["contentChanges"] == [{"text": NEW}]
version = change["textDocument"]["version"]
assert version > opened["version"]
assert change["textDocument"]["uri"] == opened["uri"]
Path("changed-once").write_text("actual latest edit received\n")
send({"method": "textDocument/publishDiagnostics", "params": {"uri": opened["uri"], "version": version, "diagnostics": [{"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 9}}, "severity": 2, "message": "Exact latest diagnostic"}]}})
recv("textDocument/didClose")
shutdown = recv("shutdown")
send({"id": shutdown["id"], "result": None})
recv("exit")
