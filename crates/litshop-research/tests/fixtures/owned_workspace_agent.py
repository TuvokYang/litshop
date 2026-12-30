#!/usr/bin/env python3
"""Owned synthetic native workspace fixture. No external provider/network/OS file tools."""
import hashlib
import json
import sys

CAP = "litshop.researchTools"
SESSION = "owned-workspace"
sequence = 0
turn = None
def read():
    return json.loads(sys.stdin.readline())
def emit(value):
    print(json.dumps(dict(jsonrpc="2.0", **value)), flush=True)
def reply(request, result):
    emit(dict(id=request["id"], result=result))
def raw(method, params, denied=False):
    global sequence
    sequence += 1
    ident = "owned-" + str(sequence)
    emit(dict(id=ident, method=method, params=params))
    response = read()
    assert response["id"] == ident
    assert ("result" in response) != denied and ("error" in response) == denied
    if not denied:
        return response["result"]
def tool(name, args, denied=False, call_id=None):
    result = raw("_litshop/research/call", dict(sessionId=SESSION, turnId=turn,
        callId=call_id or ("call-"+str(sequence+1)), name=name, arguments=args), denied)
    if not denied:
        value = result["value"]
        assert value["data_is_untrusted"] is True and value["source"] == "reviewed_study_workspace"
        return value

r = read()
assert r["method"] == "initialize" and r["params"]["clientCapabilities"]["_meta"][CAP] == {"version":1}
assert not r["params"]["clientCapabilities"].get("fs")
assert not r["params"]["clientCapabilities"].get("terminal")
reply(r, dict(protocolVersion=1, agentCapabilities={"_meta":{CAP:{"version":1}}, "sessionCapabilities":{"systemPrompt":{}}}))
r = read()
assert r["method"] == "session/new" and r["params"]["mcpServers"] == []
definitions = r["params"]["_meta"][CAP]["tools"]
cancel_mode = "--cancel" in sys.argv
stale_mode = "--stale" in sys.argv
expect = {"write_workspace_file"} if cancel_mode or stale_mode else {
    "list_workspace","read_workspace_file","create_workspace_directory","write_workspace_file",
    "delete_workspace_file","list_workspace_transactions","restore_workspace_file","verify_workspace_artifact"}
assert {d["name"] for d in definitions} == expect
reply(r, dict(sessionId=SESSION))
r = read()
assert r["method"] == "session/prompt" and r["params"]["sessionId"] == SESSION
turn = r["params"]["_meta"][CAP]["turnId"]
assert raw("_litshop/research/list", {"sessionId":SESSION,"turnId":turn})["tools"] == definitions
if cancel_mode or stale_mode:
    # The owner callback blocks while another host thread invalidates the turn
    # or project generation. A late affirmative decision must not apply.
    target = "cancelled.txt" if cancel_mode else "stale.txt"
    tool("write_workspace_file", {"path":target,"expected_sha256":"missing","encoding":"utf8","data":"never written"}, True)
    if cancel_mode:
        notification = read()
        assert notification["method"] == "session/cancel"
    reply(r, dict(stopReason="cancelled" if cancel_mode else "end_turn"))
else:
    request = json.loads(r["params"]["prompt"][-1]["text"])
    entry = tool("list_workspace", {})["entries"]
    assert any(e["path"] == "notes.txt" for e in entry)
    evidence = tool("read_workspace_file", {"path":"notes.txt","encoding":"utf8"})
    assert evidence["project_id"] == request["project_id"] and evidence["generation"] == request["generation"]
    assert evidence["data"] == request["notes"]
    assert not any(k in evidence for k in ("workspace_root","root","absolute_path"))
    tool("read_workspace_file", {"path":"../private"}, True)
    tool("read_workspace_file", {"path":"notes.txt","approved":True}, True)
    tool("read_workspace_file", {"path":"notes.txt","max_bytes":32769}, True)
    tool("create_workspace_directory", {"path":"results"})
    fresh = "fresh synthetic bytes"
    tool("write_workspace_file", {"path":"results/a.txt","expected_sha256":"missing","encoding":"utf8","data":fresh}, call_id="single-write")
    tool("write_workspace_file", {"path":"results/replay.txt","expected_sha256":"missing","encoding":"utf8","data":fresh}, True, call_id="single-write")
    tool("write_workspace_file", {"path":"results/a.txt","expected_sha256":"missing","encoding":"utf8","data":"stale"}, True)
    tool("write_workspace_file", {"path":"denied.txt","expected_sha256":"missing","encoding":"utf8","data":"owner denied"}, True)
    file = tool("read_workspace_file", {"path":"results/a.txt","encoding":"utf8"})
    assert file["data"] == fresh and file["sha256"] == hashlib.sha256(fresh.encode()).hexdigest()
    tool("delete_workspace_file", {"path":"results/a.txt","expected_sha256":file["sha256"]})
    entries = tool("list_workspace_transactions", {"limit":32})["entries"]
    deleted = next(e for e in entries if e["receipt"]["target"] == "results/a.txt" and e["receipt"]["kind"] == "delete")
    assert deleted["committed"]
    restored_receipt=tool("restore_workspace_file", {"receipt_id":deleted["receipt"]["id"],"path":"results/restored.txt","expected_sha256":file["sha256"]})["receipt"]
    verified=tool("verify_workspace_artifact",{"receipt_id":restored_receipt["id"],"path":"results/restored.txt","expected_sha256":file["sha256"]})
    assert verified["current_digest_verified"] and verified["committed_receipt_verified"]
    assert not verified["restore_lineage_verified"] and not verified["execution_verified"]
    assert verified["previous_sha256"] is None and "data" not in verified
    restored = tool("read_workspace_file", {"path":"results/restored.txt","encoding":"utf8"})
    assert restored["data"] == fresh
    tool("get_study_project", {}, True)
    raw("fs/read_text_file", {"sessionId":SESSION,"path":"/etc/passwd"}, True)
    raw("terminal/create", {"sessionId":SESSION,"command":"not authorized"}, True)
    emit(dict(method="session/update", params=dict(sessionId=SESSION, update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"OWNED_WORKSPACE_VERIFIED"}))))
    reply(r, dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":
        reply(r,{})
    elif r.get("method")=="session/prompt":
        emit(dict(id=r["id"], error=dict(code=-32603,message="Unexpected wire prompt")))
