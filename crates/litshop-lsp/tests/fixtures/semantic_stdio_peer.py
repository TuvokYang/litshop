#!/usr/bin/env python3
"""Controlled actual LSP semantic full/delta peer. Not an installed server."""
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
        k, v = line.split(b":", 1)
        if k.lower() == b"content-length":
            assert size is None
            size = int(v.strip())
    assert size is not None and 0 < size < 100000
    message = json.loads(sys.stdin.buffer.read(size))
    assert message["method"] == method
    return message

def send(message):
    body = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False).encode()
    data = b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body
    for at in range(0, len(data), 17):
        sys.stdout.buffer.write(data[at:at+17])
        sys.stdout.buffer.flush()

init = receive("initialize")
assert init["params"]["capabilities"]["textDocument"]["semanticTokens"]["requests"]["full"] == {"delta": True}
send({"id": init["id"], "result": {"capabilities":{
    "textDocumentSync":1, "semanticTokensProvider":{"legend":{"tokenTypes":["variable","keyword"],
    "tokenModifiers":["readonly"]},"full":{"delta":True}}}}})
receive("initialized")
doc = receive("textDocument/didOpen")["params"]["textDocument"]
uri = doc["uri"]
assert doc["text"] == "program p\n  integer :: item\nend program p\n"

def request_full():
    r=receive("textDocument/semanticTokens/full")
    assert r["params"] == {"textDocument":{"uri":uri}}
    return r["id"]

def request_delta(base):
    r=receive("textDocument/semanticTokens/full/delta")
    assert r["params"] == {"textDocument":{"uri":uri},"previousResultId":base}
    return r["id"]

send({"id":request_full(),"result":{"resultId":"base-1","data":[1,13,4,0,1]}})
send({"method":"textDocument/publishDiagnostics","params":{"uri":uri,"version":doc["version"],"diagnostics":[]}})
stale=request_delta("base-1")
assert receive("$/cancelRequest")["params"]["id"] == stale
change=receive("textDocument/didChange")["params"]
assert change["textDocument"]["version"]>doc["version"]
assert change["contentChanges"] == [{"text":"program p\n  integer :: next\nend program p\n"}]
send({"id":stale,"result":{"resultId":"stale-must-not-win","edits":[{"start":0,"deleteCount":5}]}})
# Unsorted integer-array edits, not normalized token positions.
send({"id":request_delta("base-1"),"result":{"resultId":"base-2","edits":[
    {"start":4,"deleteCount":1,"data":[0]},{"start":3,"deleteCount":1,"data":[1]}]}})
# Full response to a delta request is legal.
send({"id":request_delta("base-2"),"result":{"resultId":"empty-base","data":[]}})
send({"id":request_delta("empty-base"),"result":None})
# Null invalidates delta base; an explicit next request starts full.
send({"id":request_full(),"result":{"resultId":"new-base","data":[1,13,4,0,0]}})
send({"id":request_delta("new-base"),"result":{"resultId":"malformed","edits":[
    {"start":3,"deleteCount":2,"data":[1,0]},{"start":4,"deleteCount":1,"data":[0]}]}})
send({"id":request_full(),"result":{"data":[]}})
receive("textDocument/didClose")
shutdown=receive("shutdown")
send({"id":shutdown["id"],"result":None})
receive("exit")
