#!/usr/bin/python3
"""Controlled fixture only; never an actual configured language server."""
import json
import sys

def receive():
    header = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        assert line.endswith(b"\r\n")
        if line == b"\r\n":
            break
        key, value = line[:-2].split(b":", 1)
        assert key.lower() not in header
        header[key.lower()] = value.strip()
    length = int(header[b"content-length"])
    body = sys.stdin.buffer.read(length)
    assert len(body) == length
    msg = json.loads(body.decode("utf-8"))
    assert msg["jsonrpc"] == "2.0"
    return msg

def send(msg):
    body = json.dumps(dict(jsonrpc="2.0", **msg), ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    frame = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body
    # Actual stdio writes fragmented across both header and UTF-8 body.
    for i in range(0, len(frame), 3):
        sys.stdout.buffer.write(frame[i:i+3])
        sys.stdout.buffer.flush()

r = receive()
assert r["method"] == "initialize"
send(dict(id=r["id"], result={"capabilities":{"textDocumentSync":1,"semanticTokensProvider":{"legend":{"tokenTypes":["variable"],"tokenModifiers":[]},"full":True}}}))
r = receive()
assert r["method"] == "initialized"
r = receive()
assert r["method"] == "textDocument/didOpen"
d = r["params"]["textDocument"]
assert d["text"] == "中文😀"
send(dict(method="textDocument/publishDiagnostics", params={"uri":d["uri"],"version":d["version"],"diagnostics":[{"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":4}},"severity":2,"message":"警告"}]}))
r = receive()
assert r["method"] == "textDocument/semanticTokens/full"
send(dict(id=r["id"],result={"data":[0,2,2,0,0]}))
assert receive()["method"] == "textDocument/didClose"
r = receive()
assert r["method"] == "shutdown"
send(dict(id=r["id"],result=None))
assert receive()["method"] == "exit"
