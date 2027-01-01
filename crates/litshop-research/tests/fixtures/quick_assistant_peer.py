#!/usr/bin/python3
"""Controlled local protocol peer, not OS isolation evidence."""
import json
import pathlib
import sys

root = pathlib.Path(__file__).parent
with (root / "spawned").open("a") as f:
    f.write("1\n")

def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None

def send(**v):
    print(json.dumps(dict(jsonrpc="2.0", **v)), flush=True)

def reply(r, result):
    send(id=r["id"], result=result)

r = read()
assert r["method"] == "initialize"
assert not r["params"]["clientCapabilities"].get("fs")
assert not r["params"]["clientCapabilities"].get("terminal")
reply(r, dict(protocolVersion=1, agentCapabilities={"sessionCapabilities": {"systemPrompt": {}}}, authMethods=[]))
r = read()
assert r["method"] == "session/new" and not r["params"].get("mcpServers")
assert "No tools" in r["params"]["systemPrompt"]["content"][0]["text"]
assert "researchTools" not in json.dumps(r.get("_meta", {}))
sid = "quick-fixture"
reply(r, dict(sessionId=sid, models={"currentModelId":"fixture-model","availableModels":[{"modelId":"fixture-model","name":"Fixture"}]}))
count = 0
while True:
    r = read()
    if r is None:
        break
    if r["method"] == "session/prompt":
        count += 1
        assert count <= 2
        assert r["params"]["sessionId"] == sid
        assert len(r["params"]["prompt"]) == 1
        assert r["params"]["prompt"][0]["text"] == f"quick fixture {count}"
        with (root / "prompted").open("a") as f:
            f.write(f"{count}\n")
        send(method="session/update",params={"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":f"answer {count}"}}})
        reply(r,dict(stopReason="end_turn"))
    elif r["method"] == "session/close":
        if "id" in r:
            reply(r,{})
        break
    else:
        assert r["method"] == "session/cancel"
