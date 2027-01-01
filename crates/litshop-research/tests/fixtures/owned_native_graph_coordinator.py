#!/usr/bin/env python3
"""Controlled native ACP counterpart of the XML graph group fixture."""
import json
import sys

SESSION="synthetic-native-graph-coordinator"
EXT="litshop.researchTools"
serial=0

def emit(value):
    print(json.dumps(dict(jsonrpc="2.0",**value)),flush=True)

def call(turn,name,args):
    global serial
    serial+=1
    cid="graph-"+str(serial)
    emit(dict(id=cid,method="_litshop/research/call",params=dict(sessionId=SESSION,turnId=turn,callId=cid,name=name,arguments=args)))
    result=json.loads(sys.stdin.readline())
    assert result["id"]==cid and "result" in result
    return result["result"]["value"]

for line in sys.stdin:
    request=json.loads(line);m=request.get("method");p=request.get("params",{});i=request.get("id")
    if m=="initialize":
        r={"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}},"_meta":{EXT:{"version":1}}},"authMethods":[]}
    elif m=="session/new":
        assert not p.get("mcpServers")
        assert {t["name"] for t in p["_meta"][EXT]["tools"]}=={"load","call_loaded"}
        r={"sessionId":SESSION}
    elif m=="session/prompt":
        turn=p["_meta"][EXT]["turnId"]
        assert p["prompt"][-1]["text"]=="Build XML graph"
        for name in ("read_coordinator_progress","delegate_study_task","propose_prompt_graph","inspect_prompt_graph"):
            call(turn,"load",{"name":name})
        progress=call(turn,"read_coordinator_progress",{})
        assert progress["tasks"]==[] and progress["graph_revision"]==0
        candidates={x["role"]:x["candidate_id"] for x in progress["candidates"]}
        rev=progress["schedule_revision"]
        def delegate(role,title,deps):
            global rev
            d=call(turn,"delegate_study_task",{"expected_schedule_revision":rev,"title":title,"prompt":"Synthetic research graph task","dependencies":deps,"candidate_id":candidates[role]})
            assert d["status"]=="pending" and not d["dispatched"]
            rev=d["schedule_revision"]
            return d
        source=delegate("executor","XML source",[])["task_id"]
        target=delegate("verifier","XML receiver",[source])["task_id"]
        excluded=delegate("reviewer","XML excluded",[])
        edits=[{"operation":"include_task","task_id":source},{"operation":"include_task","task_id":target},
            {"operation":"declare_output","task_id":source,"port_id":"result_ready","kind":"result"},
            {"operation":"declare_input","task_id":target,"slot_id":"result_data","kind":"result"},
            {"operation":"link","source_task":source,"output_port":"result_ready","target_task":target,"input_slot":"result_data"},
            {"operation":"set_role_prompt_override","task_id":source,"text":"XML_ROLE_TEMPLATE_REPLACEMENT Analyze actual assigned evidence."},
            {"operation":"set_task_rules","task_id":source,"rules":["XML_GRAPH_SCOPED_RULE Report exact original sources."]}]
        applied=call(turn,"propose_prompt_graph",{"expected_main_revision":excluded["main_revision"],"request":{"base_revision":0,"edits":edits,"pin_task_ids":[source,target]}})
        assert applied["status"]=="applied" and applied["committed"] is True and applied["graph_revision"]==1 and len(applied["pinned_tasks"])==2
        graph=call(turn,"inspect_prompt_graph",{"revision":1})["graph"]
        assert graph["revision"]==1 and len(graph["links"])==1 and len(graph["tasks"])==2
        src=next(x for x in graph["tasks"] if x["task_id"]==source)
        assert src["role_overridden"] is True and src["coordinator_rule_count"]==1
        emit(dict(method="session/update",params={"sessionId":SESSION,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Native graph applied"}}}))
        r={"stopReason":"end_turn"}
    elif m=="session/close":r={}
    else:raise ValueError(m)
    if i is not None:emit(dict(id=i,result=r))
