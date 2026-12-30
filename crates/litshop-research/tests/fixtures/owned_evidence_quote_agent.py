#!/usr/bin/env python3
"""Owned synthetic stdio peer; no provider, web, MCP or filesystem tools."""
import json,sys
CAP="litshop.researchTools"; SESSION="owned-retained-quote"; seq=0
TOOL="read_evidence_receipt_quote"; VERIFY="verify_evidence_note"
def read(): return json.loads(sys.stdin.readline())
def emit(obj): print(json.dumps(dict(jsonrpc="2.0",**obj)),flush=True)
def reply(req,result): emit(dict(id=req["id"],result=result))
r=read();assert r["method"]=="initialize"
caps=r["params"]["clientCapabilities"]
assert caps["_meta"][CAP]=={"version":1} and not caps.get("fs") and not caps.get("terminal")
reply(r,dict(protocolVersion=1,agentCapabilities={"_meta":{CAP:{"version":1}}},sessionCapabilities={"systemPrompt":{}}))
r=read(); assert r["method"]=="session/new" and r["params"]["mcpServers"]==[]
defs=r["params"]["_meta"][CAP]["tools"]
assert {x["name"] for x in defs}=={TOOL,VERIFY}
reply(r,dict(sessionId=SESSION))
r=read();assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"];prompt=json.loads(r["params"]["prompt"][-1]["text"])
def call(name,args,deny=False):
    global seq
    seq+=1;ident=f"quote-{seq}"
    emit(dict(id=ident,method="_litshop/research/call",params=dict(sessionId=SESSION,turnId=turn,callId=ident,name=name,arguments=args)))
    resp=read();assert resp["id"]==ident and ("error" in resp)==deny
    if not deny:return resp["result"]["value"]
    if prompt.get("hidden"):
        assert prompt["hidden"] not in json.dumps(resp)
metadata=call(VERIFY,prompt["verify"])
assert prompt["expected"]["text"] not in json.dumps(metadata,ensure_ascii=False)
index=prompt["quote"]["source_index"]
source=metadata["sources"][index]
assert source["status"]=="verified"
args=dict(prompt["verify"],note_sha256=metadata["note_sha256"],source_index=index,manifest_fingerprint=source["receipt"]["manifest_fingerprint"],text_sha256=source["receipt"]["text_sha256"])
assert args==prompt["quote"]
value=call(TOOL,args);assert value==prompt["expected"]
assert value["historical_receipt_quote"] is True and value["data_is_untrusted"] is True
assert not value["scientific_validity_verified"] and not value["original_attachment_verified"]
for change in [{"source_index":15},{"note_sha256":"0"*64},{"text_sha256":"0"*64},{"expected_revision":1},{"historical_revision":1},{"path":"/private/local/file"}]:
    call(TOOL,dict(args,**change),True)
if prompt["denied"]:
    call(TOOL,prompt["denied"],True)
call("get_verified_excerpt",{"id":args["id"]},True)
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"OWNED_RECEIPT_QUOTE_VERIFIED"}))))
reply(r,dict(stopReason="end_turn"))
for line in sys.stdin:
    r=json.loads(line)
    if r.get("method")=="session/close":reply(r,{})
