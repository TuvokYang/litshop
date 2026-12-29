#!/usr/bin/env python3
"""Synthetic native ACP peer, test only. No network, provider or actual literature IO."""
import json
import sys
from pathlib import Path
CAP="litshop.researchTools"
SESSION="reference-terminal-fixture"
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc="2.0",**v)),flush=True)
def reply(request,result):emit(dict(id=request["id"],result=result))
r=read();assert r["method"]=="initialize"
assert "fs" not in r["params"]["clientCapabilities"] and "terminal" not in r["params"]["clientCapabilities"]
reply(r,dict(protocolVersion=1,agentCapabilities={"_meta":{CAP:{"version":1}},"sessionCapabilities":{"systemPrompt":{}}}))
r=read();assert r["method"]=="session/new" and r["params"]["mcpServers"]==[]
names={t["name"] for t in r["params"]["_meta"][CAP]["tools"]}
assert names=={"list_study_reference_candidates","link_study_reference"}
reply(r,dict(sessionId=SESSION))
r=read();assert r["method"]=="session/prompt";turn=r["params"]["_meta"][CAP]["turnId"]
def call(id,name,args):
    emit(dict(id=id,method="_litshop/research/call",params=dict(sessionId=SESSION,turnId=turn,callId=str(id),name=name,arguments=args)))
    response=read()
    assert response["id"]==id and "result" in response
    return response["result"]["value"]
candidates=call(1,"list_study_reference_candidates",dict(offset=0,limit=16))
assert len(candidates["items"])==1
c=candidates["items"][0]
receipt=call(2,"link_study_reference",dict(expected_project_generation=candidates["project_generation"],unit_id=c["unit_id"],expected_literature_revision=c["revision"]))
assert set(receipt)=={"reference_id","generation","committed","terminal","requires_fresh_scope"}
assert receipt["committed"] and receipt["terminal"] and receipt["requires_fresh_scope"]
assert receipt["generation"]==candidates["project_generation"]+1
# Test harness's explicitly owned marker, not a production provider/file tool.
Path(sys.argv[1]).write_text(json.dumps(receipt))
reply(r,dict(stopReason="end_turn"))
