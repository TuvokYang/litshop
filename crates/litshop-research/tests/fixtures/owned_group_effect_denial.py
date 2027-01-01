#!/usr/bin/env python3
"""Controlled ACP group peer: synthetic requests only, no effects executed."""
import hashlib
import html
import json
import sys

mode, trace = sys.argv[1:3]
EXT = "litshop.researchTools"
SESSION = "owned-reviewer-denial-" + mode
OPS = ("write_workspace_file", "delete_workspace_file", "run_program", "search_public_literature")
serial = 0


def record(line):
    with open(trace, "a", encoding="utf-8") as out:
        out.write(line + "\n")


def read():
    return json.loads(sys.stdin.readline())


def emit(value):
    print(json.dumps(dict(jsonrpc="2.0", **value)), flush=True)


def reply(request, result):
    emit(dict(id=request["id"], result=result))


def message(text):
    emit(dict(method="session/update", params=dict(sessionId=SESSION, update=dict(
        sessionUpdate="agent_message_chunk", content=dict(type="text", text=text)))))


def call(turn, name, arguments, denied=False):
    global serial
    serial += 1
    cid = "denial-" + str(serial)
    emit(dict(id=cid, method="_litshop/research/call", params=dict(sessionId=SESSION,
        turnId=turn, callId=cid, name=name, arguments=arguments)))
    response = read()
    assert response["id"] == cid, response
    if denied:
        assert "error" in response and "result" not in response, response
        return None
    assert "result" in response and "error" not in response, response
    return response["result"]["value"]


def args_for(op):
    if op == "write_workspace_file":
        return dict(path="not-created.txt", expected_sha256="missing", encoding="utf8", data="fixture write")
    if op == "delete_workspace_file":
        return dict(path="keep.txt", expected_sha256=hashlib.sha256(b"fixture intact").hexdigest())
    if op == "run_program":
        return dict(program="fixture-not-a-program", args=[])
    if op == "search_public_literature":
        return dict(query="Synthetic fixture", limit=1)
    raise AssertionError(op)


record("spawn:" + mode)
assert mode != "reviewer", "No isolated Reviewer has been admitted"
req = read()
assert req["method"] == "initialize"
caps = {"_meta": {EXT: {"version": 1}}, "sessionCapabilities": {"systemPrompt": {}}} if mode != "xml" else {}
reply(req, {"protocolVersion": 1, "agentCapabilities": caps, "authMethods": []})
req = read()
assert req["method"] == "session/new" and req["params"]["mcpServers"] == []
if mode != "xml":
    assert {t["name"] for t in req["params"]["_meta"][EXT]["tools"]} == {"load", "call_loaded"}
else:
    assert EXT not in req["params"].get("_meta", {})
reply(req, {"sessionId": SESSION})
req = read()
assert req["method"] == "session/prompt"
if mode == "coordinator":
    turn = req["params"]["_meta"][EXT]["turnId"]
    call(turn, "load", {"name": "read_coordinator_progress"})
    call(turn, "load", {"name": "delegate_study_task"})
    cases = [("executor", "native-cases")] + [
        ("verifier", prefix + op) for op in OPS for prefix in ("load-", "direct-")]
    for role, case in cases:
        progress = call(turn, "read_coordinator_progress", {})
        candidate = next(c for c in progress["candidates"] if c["role"] == role)
        result = call(turn, "delegate_study_task", dict(
            expected_schedule_revision=progress["schedule_revision"], title=case,
            prompt="DENIAL_CASE:" + case, dependencies=[], candidate_id=candidate["candidate_id"]))
        assert result["status"] == "pending" and not result["dispatched"], result
    message("GROUP_DENIAL_TASKS_CREATED")
    reply(req, {"stopReason": "end_turn"})
elif mode == "native":
    turn = req["params"]["_meta"][EXT]["turnId"]
    wire = req["params"]["prompt"][-1]["text"]
    selected = "DENIAL_CASE:selected-effects" in wire
    assert selected or "DENIAL_CASE:native-cases" in wire
    record("prompt:selected-effects" if selected else "prompt:native-cases")
    for op in OPS[:2] if selected else OPS:
        if selected:
            loaded = call(turn, "load", {"name": op})
            assert loaded["tool"]["name"] == op, loaded
        else:
            call(turn, "load", {"name": op}, denied=True)
        call(turn, "call_loaded", {"name": op, "arguments": args_for(op)}, denied=True)
        record(("selected-denied:" if selected else "denied:") + op)
    call(turn, "load", {"name": "task_descriptor"})
    call(turn, "task_descriptor", {"title": "Denial test", "summary": "No effects authorized."})
    call(turn, "load", {"name": "complete"})
    call(turn, "complete", {"outcome": "completed", "report": "GROUP_DENIALS_VERIFIED",
                           "checklist": [], "dependencies": []})
    message("GROUP_DENIALS_VERIFIED")
    reply(req, {"stopReason": "end_turn"})
else:
    wire = json.loads(req["params"]["prompt"][-1]["text"])["explicit_user_request"]
    case = next(prefix+op for op in OPS for prefix in ("load-", "direct-")
                if "DENIAL_CASE:"+prefix+op in wire)
    record("prompt:" + case)
    if case.startswith("load-"):
        name, arguments = "load", {"name": case[5:]}
    else:
        name, arguments = case[7:], args_for(case[7:])
    # An unapproved XML effect must never yield a continuation or success.
    payload = html.escape(json.dumps(arguments), quote=True)
    message('<tool_call name="' + name + '" id="effect-1"><arguments>' + payload + '</arguments></tool_call>')
    reply(req, {"stopReason": "end_turn"})
for line in sys.stdin:
    req = json.loads(line)
    if req.get("method") == "session/close":
        if "id" in req:
            reply(req, {})
    else:
        # A provider second prompt after a denied effect would violate the
        # actual close/no-fallback contract. Preserve this evidence on disk.
        record("unexpected:" + str(req.get("method")))
        raise AssertionError(req.get("method"))
