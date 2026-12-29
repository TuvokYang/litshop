#!/usr/bin/env python3
"""Synthetic native ACP lifecycle peer. No credentials, capabilities, or external I/O."""
import json, sys
CAP = "litshop.researchTools"
SESSION = "lifecycle-attempt-fixture"
def read(): return json.loads(sys.stdin.readline())
def emit(v): print(json.dumps(dict(jsonrpc="2.0", **v)), flush=True)
def reply(r, result): emit(dict(id=r["id"], result=result))
r=read(); assert r["method"]=="initialize"
assert not r["params"]["clientCapabilities"].get("fs") and not r["params"]["clientCapabilities"].get("terminal")
reply(r,dict(protocolVersion=1,agentCapabilities={"_meta":{CAP:{"version":1}},"sessionCapabilities":{"systemPrompt":{}}}))
r=read(); assert r["method"]=="session/new" and r["params"]["mcpServers"]==[]
assert {d["name"] for d in r["params"]["_meta"][CAP]["tools"]}=={"complete","ask_question","phase_report"}
reply(r,dict(sessionId=SESSION)); r=read(); assert r["method"]=="session/prompt"
turn=r["params"]["_meta"][CAP]["turnId"]; seq=0

def tool(name,args,denied=False,call_id=None,turn_id=None):
    global seq
    seq+=1
    emit(dict(id=seq,method="_litshop/research/call",params=dict(sessionId=SESSION,turnId=turn_id or turn,callId=call_id or str(seq),name=name,arguments=args)))
    v=read(); assert v["id"]==seq and ("error" in v)==denied
    return None if denied else v["result"]["value"]

phase={"phase":"review","report":"read synthetic evidence"}
assert tool("phase_report",phase)["phase_recorded"] is True
tool("phase_report",{"phase":"spam","report":"not meaningful"},True)
q={"question":"first deny", "options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]}
tool("ask_question",q,True)
tool("ask_question",q,True)
q["question"]="second answer"
tool("ask_question",q,True,turn_id="stale-turn")
a=tool("ask_question",q,call_id="one-answer"); assert a["owner_answer"]=={"kind":"option","id":"b"} and not a["grants_permission"]
tool("ask_question",q,True,call_id="one-answer")
assert tool("phase_report",{"phase":"verification","report":"still blocked"})["terminal"] is False
report={"outcome":"blocked","report":"still blocked", "checklist":[{"item":"validate","done":False}], "dependencies":[{"id":"dependency","resolved":False}]}
assert tool("complete",report)=={"report_recorded":True,"terminal":True,"success_verified":False}
tool("complete",report,True)
tool("phase_report",phase,True)
seq+=1; emit(dict(id=seq,method="_litshop/research/list",params=dict(sessionId=SESSION,turnId=turn))); assert "error" in read()
emit(dict(method="session/update",params=dict(sessionId=SESSION,update=dict(sessionUpdate="agent_message_chunk",content={"type":"text","text":"LIFECYCLE_FIXTURE_REAL_END"}))))
# Deliberately report a different real stop reason; host must not forge end_turn.
if len(sys.argv)>1 and sys.argv[1]=="healthy":
    reply(r,dict(stopReason="end_turn"))
    previous=turn; r=read(); assert r["method"]=="session/prompt";turn=r["params"]["_meta"][CAP]["turnId"];assert turn!=previous
    tool("phase_report",phase,True,turn_id=previous)
    report={"outcome":"completed","report":"second verified claim","checklist":[{"item":"check","done":True}],"dependencies":[]}
    assert tool("complete",report)["success_verified"] is False
    reply(r,dict(stopReason="end_turn"))
else: reply(r,dict(stopReason="max_tokens"))
