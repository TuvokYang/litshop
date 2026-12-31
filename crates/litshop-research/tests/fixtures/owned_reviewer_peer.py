"""Owned protocol fixture. No provider, files, credentials or remote connections."""
import json
import sys

def emit(**obj):
    print(json.dumps(dict(jsonrpc="2.0", **obj)), flush=True)

def read():
    return json.loads(sys.stdin.readline())

m = read()
assert m["method"] == "initialize"
caps = m["params"]["clientCapabilities"]
assert "fs" not in caps and "terminal" not in caps
emit(id=m["id"],result={"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}}})
m = read()
assert m["method"] == "session/new"
p = m["params"]
assert p["mcpServers"] == [] and "tools" not in json.dumps(p.get("_meta",{}))
assert "verdict" in json.dumps(p)
sid = "independent-control-only"
emit(id=m["id"], result={"sessionId":sid})
m = read()
assert m["method"] == "session/prompt" and m["params"]["sessionId"] == sid
q = json.loads(m["params"]["prompt"][-1]["text"])
assert set(q) == {"version","nonce","subject_sha256","expires_at_ms","operation_sha256","precondition_sha256","scope_fingerprint","facts"}
# An attempted ACP host callback has no dispatch capability on this channel.
emit(id=900,method="_litshop/research/list",params={"sessionId":sid,"turnId":"denied"})
assert "error" in read()
r = {k:q[k] for k in ("version","nonce","subject_sha256","expires_at_ms")}
r.update(verdict=sys.argv[1],reason="Synthetic decision")
emit(method="session/update",params={"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":json.dumps(r)}}})
emit(id=m["id"],result={"stopReason":"end_turn"})
