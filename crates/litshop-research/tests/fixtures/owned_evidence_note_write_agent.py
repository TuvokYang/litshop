#!/usr/bin/env python3
"""Local fixture only. No provider, MCP, web or direct library access."""
import json, sys
CAP="litshop.researchTools"
SESSION="owned-evidence-write"
seq=0
def read(): return json.loads(sys.stdin.readline())
def emit(value): print(json.dumps(dict(jsonrpc="2.0",**value)),flush=True)
def reply(req,result): emit(dict(id=req["id"],result=result))
r=read()
assert r["method"]=="initialize" and r["params"]["clientCapabilities"]["_meta"][CAP]=={"version":1}
reply(r,dict(protocolVersion=1,agentCapabilities={"_meta":{CAP:{"version":1}}},sessionCapabilities={"systemPrompt":{}}))
r=read()
assert r["method"]=="session/new" and r["params"]["mcpServers"]==[]
defs=r["params"]["_meta"][CAP]["tools"]
assert {d["name"] for d in defs}=={"get_verified_excerpt","add_evidence_note"}
reply(r,dict(sessionId=SESSION))
r=read()
assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"]
request=json.loads(r["params"]["prompt"][-1]["text"])
def call(name,args,deny=False,call_id=None):
    global seq
    seq+=1; ident=f"request-{seq}"
    emit(dict(id=ident,method="_litshop/research/call",params=dict(sessionId=SESSION,turnId=turn,callId=call_id or f"call-{seq}",name=name,arguments=args)))
    response=read()
    assert response["id"]==ident
    assert ("error" in response)==deny
    if not deny: return response["result"]["value"]
sources=[]
for selection in request["source_requests"]:
    snapshot=call("get_verified_excerpt",selection)
    sources.append(dict(selection,manifest_fingerprint=snapshot["manifest_fingerprint"],text_sha256=snapshot["text_sha256"]))
args=dict(id=request["id"],expected_revision=request["revision"],text="reviewed analysis",uncertainty="Provisional. Scientific conclusion requires verification.",sources=sources)
if request.get("cancel") or request.get("deadline"):
    args["text"]="cancel during review" if request.get("cancel") else "elapsed review deadline"
    call("add_evidence_note",args,True)
else:
    bad=dict(args,sources=[dict(sources[0],text="invented quote")])
    call("add_evidence_note",bad,True)
    bad=dict(args,sources=[dict(sources[0],text_sha256="0"*64)])
    call("add_evidence_note",bad,True)
    call("add_evidence_note",dict(args,text="owner denied"),True)
    receipt=call("add_evidence_note",args,call_id="approved-once")
    assert receipt["committed"] is True and receipt["revision"]==request["revision"]+1
    assert receipt["source_count"]==len(sources) and receipt["scientific_validity_verified"] is False
    assert "relative_path" not in json.dumps(receipt) and "sources" not in receipt
    call("add_evidence_note",args,True,call_id="approved-once")
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"OWNED_EVIDENCE_NOTE_WRITE"}))))
reply(r,dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":reply(r,{})
