#!/usr/bin/env python3
"""Actual local ACP manual actor and XML Coordinator reclaim peer."""
import html
import json
import sys
import xml.etree.ElementTree as ET

SESSION="synthetic-xml-reclaim"
serial=0
stage=""
main=False
notified=0
request_id=None

def emit(value):
    print(json.dumps(dict(jsonrpc="2.0",**value)),flush=True)

def tool(name,args,next_stage):
    global serial,stage
    serial+=1;stage=next_stage
    return '<tool_call name="'+name+'" id="reclaim-'+str(serial)+'"><arguments>'+html.escape(json.dumps(args),quote=True)+'</arguments></tool_call>'

for line in sys.stdin:
    r=json.loads(line);p=r.get("params",{});m=r["method"]
    if m=="initialize":
        answer={"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}},"authMethods":[]}
    elif m=="session/new":
        assert not p.get("mcpServers") and "litshop.researchTools" not in p.get("_meta",{})
        main="systemPrompt" in p
        if main:
            prompt=p["systemPrompt"]["content"][0]["text"]
            assert "XML research tool mode" in prompt and "list_task_reclaims" in prompt and "decide_task_reclaim" in prompt
        answer={"sessionId":SESSION}
    elif m=="session/prompt":
        text=p["prompt"][-1]["text"]
        assert main, "Manual actor must not be sent the Coordinator notification"
        if text=="Hold logical turn":
            assert stage=="" and notified==0
            out=tool("load",{"name":"read_coordinator_progress"},"hold-loaded")
        elif text.startswith("Terminal task reclaim request "):
            assert stage=="hold-complete" and notified==0, "Notification crossed an open XML logical turn or replayed"
            notified+=1;request_id=text.split(" request ",1)[1].split(".",1)[0]
            out=tool("load",{"name":"list_task_reclaims"},"load-list")
        elif text.startswith("<tool_result "):
            frame=ET.fromstring(text);data=json.loads(frame.find("untrusted_json").text)
            if stage=="hold-loaded":out=tool("read_coordinator_progress",{},"hold-progress")
            elif stage=="hold-progress":out="Original logical input complete";stage="hold-complete"
            elif stage=="load-list":out=tool("load",{"name":"decide_task_reclaim"},"load-decide")
            elif stage=="load-decide":out=tool("list_task_reclaims",{"after":0,"limit":8},"listed")
            elif stage=="listed":
                assert len(data["requests"])==1
                item=data["requests"][0];assert item["request_id"]==request_id
                out=tool("decide_task_reclaim",{"request_id":request_id,"expected_request_revision":item["request_revision"],"expected_main_revision":data["main_revision"],"approved":True,"reason":"Re-review before fresh dispatch"},"decided")
            elif stage=="decided":
                assert data["status"]=="approved" and data["dispatched"] is False and data["request_id"]==request_id
                out="Actual reviewed reclaim decision";stage="complete"
            else:raise AssertionError("Unexpected XML result stage")
        else:raise AssertionError("Unexpected prompt")
        emit(dict(method="session/update",params={"sessionId":SESSION,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":out}}}))
        answer={"stopReason":"end_turn"}
    elif m=="session/close":answer={}
    else:raise ValueError(m)
    if "id" in r:emit(dict(id=r["id"],result=answer))
