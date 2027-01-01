#!/usr/bin/python3
"""Controlled text-only ACP pause/close race peer, no sandbox assertion."""
import json
import pathlib
import sys
import time

root = pathlib.Path(__file__).parent

def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None

def send(**v):
    print(json.dumps(dict(jsonrpc="2.0", **v)), flush=True)

def reply(r, result):
    send(id=r["id"], result=result)

def update(value):
    send(method="session/update", params={"sessionId": sid, "update": value})

r = read()
assert r["method"] == "initialize"
assert not r["params"]["clientCapabilities"].get("fs")
assert not r["params"]["clientCapabilities"].get("terminal")
reply(r, dict(protocolVersion=1, agentCapabilities={"sessionCapabilities": {"systemPrompt": {}}}, authMethods=[]))
r = read()
assert r["method"] == "session/new" and not r["params"].get("mcpServers")
sid = "quick-pause-session"
reply(r, dict(sessionId=sid, models={"currentModelId":"fixture-model","availableModels":[{"modelId":"fixture-model","name":"Fixture"}]}))
with (root / "spawned").open("a") as f:
    f.write("1\n")

expected = [
    ("pause request", "Deferred pause answer"),
    ("next request", "Normal answer"),
    ("close race request", "Deferred final answer"),
]
count = 0
while True:
    r = read()
    if r is None:
        break
    if r["method"] == "session/prompt":
        count += 1
        text, answer = expected[count-1]
        assert r["params"]["sessionId"] == sid
        assert r["params"]["prompt"] == [{"type":"text","text":text}]
        with (root / "prompted").open("a") as f:
            f.write(f"{count}\n")
        update({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":answer}})
        # This following non-text update proves the previous text reached
        # the actual ACP worker, even though the ResultGuard defers release.
        update({"sessionUpdate":"notice","severity":"info","title":f"gate {count}"})
        if count in (1,3):
            cancel = read()
            assert cancel["method"] == "session/cancel" and cancel["params"]["sessionId"] == sid
            if count == 3:
                end = time.monotonic() + 4
                while not (root / "release-final").exists():
                    assert time.monotonic() < end
                    time.sleep(0.005)
            reply(r, dict(stopReason="cancelled"))
        else:
            reply(r, dict(stopReason="end_turn"))
    elif r["method"] == "session/close":
        if "id" in r:
            reply(r,{})
        break
    else:
        assert r["method"] == "session/cancel"
