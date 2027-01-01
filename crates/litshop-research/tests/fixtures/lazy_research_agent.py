#!/usr/bin/env python3
"""Owned isolated ACP fixture. No provider, network, MCP, or OS tool use."""
import json
import sys

CAP = "litshop.researchTools"
SESSION = "synthetic-recipe"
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
assert {t["name"] for t in definitions} == {"load", "call_loaded"}
reply(r, dict(sessionId=SESSION))
r=read()
assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"]
assert call("_litshop/research/list", {})["tools"] == definitions
tool("get_item", {"id":"a"}, True)
tool("call_loaded", {"name":"get_item","arguments":{"id":"a"}}, True)
assert tool("load", {"name":"get_item"})["tool"]["name"] == "get_item"
assert {t["name"] for t in call("_litshop/research/list", {})["tools"]} == {"load","call_loaded","get_item"}
assert tool("get_item", {"id":"a"}) == {"id":"a"}
assert tool("call_loaded", {"name":"get_item","arguments":{"id":"b"}}) == {"id":"b"}
tool("call_loaded", {"name":"unregistered","arguments":{}}, True)
tool("load", {"name":"unregistered"}, True)
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"LAZY_NATIVE_VERIFIED"}))))
reply(r,dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":
        reply(r,{})
