#!/usr/bin/python3
"""Controlled actual Quick text peer. No outside provider or file/tool access."""
import json
import pathlib
import sys

root = pathlib.Path(__file__).parent
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
def send(**value):
    print(json.dumps(dict(jsonrpc="2.0", **value)), flush=True)
def reply(request, result):
    send(id=request["id"], result=result)

r = read()
assert r["method"] == "initialize"
assert not r["params"]["clientCapabilities"].get("fs")
assert not r["params"]["clientCapabilities"].get("terminal")
reply(r, dict(protocolVersion=1, agentCapabilities={"sessionCapabilities": {"systemPrompt": {}}}, authMethods=[]))
r = read()
assert r["method"] == "session/new" and not r["params"].get("mcpServers")
sid = "quick-material-session"
reply(r, dict(sessionId=sid, models={"currentModelId":"fixture-model","availableModels":[{"modelId":"fixture-model","name":"Fixture"}]}))
count = 0
while True:
    r = read()
    if r is None:
        break
    if r["method"] == "session/prompt":
        count += 1
        with (root / "material-prompted").open("a") as f:
            f.write(f"{count}\n")
        assert count == 1, "A stale material prompt reached the actual provider"
        assert r["params"]["sessionId"] == sid
        blocks = r["params"]["prompt"]
        assert len(blocks) == 1 and blocks[0]["type"] == "text"
        wire = blocks[0]["text"]
        assert "UNSELECTED_" not in wire and str(root) not in wire
        assert "not-sent-" not in wire and "relative_path" not in wire
        frame, payload = wire.split("\n", 1)
        assert "untrusted source data" in frame
        body = json.loads(payload)
        assert body["schema"] == "litshop.quick-assistant-materials.v1"
        assert body["request"] == "Explain selected evidence"
        assert len(body["materials"]) == 2
        cite, quote = body["materials"]
        assert cite["kind"] == "literature" and cite["citation"]["title"] == "Selected paper"
        assert quote == {"kind":"literature_excerpt","citation":cite["citation"],"excerpt":"Selected result 中文"}
        send(method="session/update", params={"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Material answer"}}})
        reply(r, dict(stopReason="end_turn"))
    elif r["method"] == "session/close":
        if "id" in r:
            reply(r,{})
        break
    else:
        assert r["method"] == "session/cancel"
