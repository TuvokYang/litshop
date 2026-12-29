#!/usr/bin/env python3
"""Owned isolated ACP fixture. No provider, network, MCP, or OS tool use."""
import json
import sys

CAP = "litshop.researchTools"
SESSION = "synthetic-note-receipt"
sequence = 0
turn = None
def read():
    return json.loads(sys.stdin.readline())
def emit(value):
    print(json.dumps(dict(jsonrpc="2.0", **value)), flush=True)
def reply(request, result):
    emit(dict(id=request["id"], result=result))
def call(method, params, denied=False):
    global sequence
    sequence += 1
    ident = "owned-" + str(sequence)
    emit(dict(id=ident, method=method, params=dict(sessionId=SESSION, turnId=turn, **params)))
    result = read()
    assert result["id"] == ident
    assert ("result" in result) != denied
    assert ("error" in result) == denied
    if not denied:
        return result["result"]
def tool(name, args, denied=False):
    receipt = call("_litshop/research/call", dict(callId="call-" + str(sequence+1), name=name, arguments=args), denied)
    if not denied:
        return receipt["value"]

r = read()
assert r["method"] == "initialize" and r["params"]["clientCapabilities"]["_meta"][CAP] == {"version":1}
reply(r, dict(protocolVersion=1, agentCapabilities={"_meta": {CAP:{"version":1}}, "sessionCapabilities":{"systemPrompt":{}}}))
r = read()
assert r["method"] == "session/new" and r["params"]["mcpServers"] == []
definitions = r["params"]["_meta"][CAP]["tools"]
reply(r, dict(sessionId=SESSION))
r=read()
assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"]
request=json.loads(r["params"]["prompt"][-1]["text"])
name="verify_evidence_note"
assert {t["name"] for t in definitions} == ({name,"get_attachment_excerpt"} if request["attach"] else {name})
assert call("_litshop/research/list", {})["tools"]==definitions
args=request["args"]
result=tool(name,args)
assert result==request["expected"]
assert "private" not in json.dumps(result)
if not request["attach"]:
    assert request["hidden"] not in json.dumps(result)
    tool(name,dict(args,include_attachments=True),True)
    tool(name,dict(args,id=request["hidden"]),True)
tool(name,dict(args,expected_revision=1),True)
tool(name,dict(args,note_id="00000000-0000-0000-0000-000000000000"),True)
tool(name,dict(args,path="/etc/passwd"),True)
tool(name,dict(args,include_attachments="true"),True)
tool("get_item",{"id":args["id"]},True)
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"OWNED_EVIDENCE_RECEIPT_VERIFIED"}))))
reply(r,dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":
        reply(r,{})
