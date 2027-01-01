#!/usr/bin/env python3
"""Controlled actual process used only by the LSP service integration test."""
import json
import signal
import sys

signal.alarm(15)

def receive(method):
    size = None
    while True:
        line = sys.stdin.buffer.readline()
        assert line.endswith(b"\r\n")
        if line == b"\r\n":
            break
        key, value = line.split(b":", 1)
        if key.lower() == b"content-length":
            assert size is None
            size = int(value.strip())
    assert size is not None and 0 < size < 100000
    message = json.loads(sys.stdin.buffer.read(size))
    assert message["method"] == method
    return message

def send(message):
    body = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False).encode()
    data = b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body
    for offset in range(0, len(data), 11):
        sys.stdout.buffer.write(data[offset:offset+11])
        sys.stdout.buffer.flush()

init = receive("initialize")
assert init["params"]["rootUri"].startswith("file:")
assert init["params"]["initializationOptions"] == {"fixture": True}
send({"id": init["id"], "result": {"capabilities": {"textDocumentSync": {
    "openClose": True, "change": 1}, "diagnosticProvider": {
    "interFileDependencies": False, "workspaceDiagnostics": False}}}})
receive("initialized")
opened = receive("textDocument/didOpen")["params"]["textDocument"]
assert opened["languageId"] == "fortran"
assert opened["text"] == "program p\n  integer :: item\nend program p\n"
old = opened["version"]
rows = [{"range": {"start": {"line": 1, "character": 13},
                   "end": {"line": 1, "character": 17}},
         "severity": 2, "message": "Controlled warning", "source": "fixture", "code": 7}]
def push(version, items):
    params = {"uri": opened["uri"], "diagnostics": items}
    if version is not None:
        params["version"] = version
    send({"method": "textDocument/publishDiagnostics", "params": params})
push(old, rows)
change = receive("textDocument/didChange")["params"]
new = change["textDocument"]["version"]
assert new > old and change["textDocument"]["uri"] == opened["uri"]
assert change["contentChanges"] == [{"text": "program p\n  integer :: next\nend program p\n"}]
push(None, rows)
push(old, rows)
push(None, [])
push(new, [])
pull = receive("textDocument/diagnostic")
assert pull["params"]["textDocument"]["uri"] == opened["uri"]
send({"id": pull["id"], "result": {"kind": "full", "items": rows}})
receive("textDocument/didClose")
shutdown = receive("shutdown")
send({"id": shutdown["id"], "result": None})
receive("exit")
