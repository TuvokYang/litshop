#!/usr/bin/python3
"""Controlled local protocol-only summary peer. Not an isolation attestation."""
import json
import pathlib
import sys

mode = sys.argv[1]
assert mode in ("native", "xml")
root = pathlib.Path(__file__).parent
with (root / "spawned").open("a") as f:
    f.write(mode + "\n")

def read():
    return json.loads(sys.stdin.readline())

def send(**v):
    print(json.dumps(dict(jsonrpc="2.0", **v)), flush=True)

def reply(r, result):
    send(id=r["id"], result=result)

r = read()
assert r["method"] == "initialize"
assert not r["params"]["clientCapabilities"].get("fs")
assert not r["params"]["clientCapabilities"].get("terminal")
cap = {"_meta": {"litshop.researchTools": {"version": 1}}} if mode == "native" else {}
reply(r, dict(protocolVersion=1, agentCapabilities=cap, authMethods=[]))
r = read()
assert r["method"] == "session/new" and not r["params"].get("mcpServers")
assert "_meta" not in r["params"]
sid = "dedicated-summary-fixture-" + mode
reply(r, dict(sessionId=sid, models={"currentModelId":"fixture-model","availableModels":[{"modelId":"fixture-model","name":"Fixture"}]}))
r = read()
assert r["method"] == "session/prompt" and "_meta" not in r["params"]
assert r["params"]["sessionId"] == sid and len(r["params"]["prompt"]) == 1
wire = r["params"]["prompt"][0]["text"]
policy, body = wire.split("\n", 1)
assert "Do not call tools" in policy
body = json.loads(body)
assert set(body) == {"sourceRevision", "authoredTitle", "permanentTitle", "status", "recentReports", "todos", "stats"}
assert body["authoredTitle"] == "Fixture task" and body["status"] == "succeeded"
assert body["permanentTitle"] is None and body["recentReports"] == ["Observed task milestone"]
# Explicitly verify no host file access, even when the peer attempts a request.
send(id="denied-read", method="fs/read_text_file", params={"sessionId":sid,"path":"/litshop-summary-fixture-nonexistent"})
assert "error" in read()
with (root / "prompted").open("a") as f:
    f.write(mode + "\n")
answer = json.dumps({"title":"Fixture summary","overview":"Observed task progress","sourceRevision":body["sourceRevision"]})
send(method="session/update",params={"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":answer}}})
reply(r, dict(stopReason="end_turn"))
# Host must close/reap after the one physical prompt. Never accept a second.
for line in sys.stdin:
    r = json.loads(line)
    assert r["method"] != "session/prompt"
    if r["method"] == "session/close":
        if "id" in r: reply(r,{})
        break
    assert r["method"] == "session/cancel"
