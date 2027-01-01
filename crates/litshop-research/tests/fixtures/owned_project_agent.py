#!/usr/bin/env python3
"""Owned isolated ACP fixture. No provider, network, MCP, or OS tool use."""
import json
import sys

CAP = "litshop.researchTools"
SESSION = "synthetic-project"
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
names = {t["name"] for t in definitions}
allowed = {"search_library","get_item","get_study_project","list_study_references","get_study_reference"}
lazy = names == {"load","call_loaded"}
# Reused by both raw static ACP protocol and scoped lazy scheduled adapter.
assert lazy or names == allowed
assert r["params"]["systemPrompt"]["mode"] == "append"
reply(r, dict(sessionId=SESSION))
r = read()
assert r["method"] == "session/prompt" and r["params"]["sessionId"] == SESSION
turn = r["params"]["_meta"][CAP]["turnId"]
request = json.loads(r["params"]["prompt"][-1]["text"])
assert call("_litshop/research/list", {})["tools"] == definitions
if lazy:
    tool("get_study_project", {}, True)
    for name in sorted(allowed):
        assert tool("load",{"name":name})["tool"]["name"] == name
    tool("load",{"name":"add_note"},True)
    assert {t["name"] for t in call("_litshop/research/list",{})["tools"]} == names | allowed
project = tool("get_study_project", {})
assert project["project_id"] == request["project_id"] and project["generation"] == request["generation"]
assert project["reference_count"] == 2 and project["data_is_untrusted"]
references = tool("list_study_references", {"limit":32})
assert references["total"] == 2 and references["next_offset"] is None
missing = next(v for v in references["references"] if v["id"] == request["missing_ref"])
assert missing["current"]["status"] == "missing" and missing["current"]["literature"]["doi"] == request["missing_doi"]
history = tool("get_study_reference", {"id":request["missing_ref"]})
assert history["current_status"] == "missing" and len(history["history"]) == 2
assert history["history"][0]["status"] == "attached"
assert [v["id"] for v in tool("search_library", {"query":"Quartz"})["items"]] == [request["allowed"]]
assert tool("get_item", {"id":request["allowed"]})["id"] == request["allowed"]
tool("get_item", {"id":request["missing_unit"]}, True)
tool("get_item", {"id":request["unrelated"]}, True)
tool("get_study_project", {"project_id":request["project_id"]}, True)
tool("get_study_reference", {"id":request["unrelated"]}, True)
tool("add_note", {"id":request["allowed"],"text":"not authorized"}, True)
tool("list_study_references", {"limit":999}, True)
emit(dict(method="session/update", params=dict(sessionId=SESSION, update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"OWNED_PROJECT_VERIFIED"}))))
reply(r, dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method") == "session/close":
        reply(r,{})
    elif r.get("method") == "session/prompt":
        # A post-revocation prompt must be denied on the host before wire send.
        emit(dict(id=r["id"], error=dict(code=-32603, message="Unexpected wire prompt")))
