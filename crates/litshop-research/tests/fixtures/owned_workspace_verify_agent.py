#!/usr/bin/env python3
"""Owned isolated ACP fixture. No provider, network, MCP, or OS tool use."""
import json
import sys

CAP = "litshop.researchTools"
SESSION = "synthetic-artifact-verify"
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
assert {t["name"] for t in definitions} == {"verify_workspace_artifact"}
reply(r,dict(sessionId=SESSION))
r=read()
assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"]
request=json.loads(r["params"]["prompt"][-1]["text"])
assert call("_litshop/research/list", {})["tools"]==definitions
name="verify_workspace_artifact"
for input_key,expected_key in [("args","expected"),("restore_args","restore")]:
    got=tool(name,request[input_key])
    assert got==request[expected_key] and "data" not in got
    assert got["current_digest_verified"] and got["committed_receipt_verified"]
    assert not got["execution_verified"] and not got["scientific_validity_verified"]
args=request["args"]
tool(name,request["foreign"],True)
tool(name,dict(args,expected_previous_sha256="0"*64),True)
tool(name,dict(args,path=".litshop-workspace/transactions"),True)
tool(name,dict(args,path="../other"),True)
tool(name,dict(args,project_id="unreviewed"),True)
tool("read_workspace_file",{"path":args["path"]},True)
tool("list_workspace_transactions",{},True)
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"WORKSPACE_ARTIFACT_VERIFIED"}))))
reply(r,dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":
        reply(r,{})
