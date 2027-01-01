#!/usr/bin/env python3
"""Real local ACP XML proposal peer; bad calls terminate separate inputs."""
import hashlib
import html
import json
import sys
import xml.etree.ElementTree as ET

SESSION="synthetic-xml-result"
serial=0
stage=""
intent=""
previous=None

def emit(value):
    print(json.dumps(dict(jsonrpc="2.0",**value)),flush=True)

def tool(name,args,next_stage):
    global serial,stage
    serial+=1;stage=next_stage
    return '<tool_call name="'+name+'" id="result-'+str(serial)+'"><arguments>'+html.escape(json.dumps(args),quote=True)+'</arguments></tool_call>'

for line in sys.stdin:
    r=json.loads(line);p=r.get("params",{});m=r["method"]
    if m=="initialize":
        answer={"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}},"authMethods":[]}
    elif m=="session/new":
        assert not p.get("mcpServers") and "litshop.researchTools" not in p.get("_meta",{})
        prompt=p["systemPrompt"]["content"][0]["text"]
        assert "XML research tool mode" in prompt and "prepare_research_result" in prompt
        assert "decide_task_reclaim" not in prompt
        answer={"sessionId":SESSION}
    elif m=="session/prompt":
        text=p["prompt"][-1]["text"]
        if text in ("Prepare result","Bad result hash","Bad result path"):
            intent=text;out=tool("load",{"name":"read_coordinator_progress"},"progress-load")
        elif text=="Stale result":
            assert previous is not None;out=tool("prepare_research_result",previous,"denied")
        elif text.startswith("<tool_result "):
            frame=ET.fromstring(text);data=json.loads(frame.find("untrusted_json").text)
            if stage=="progress-load":out=tool("load",{"name":"prepare_research_result"},"proposal-load")
            elif stage=="proposal-load":out=tool("read_coordinator_progress",{},"read")
            elif stage=="read":
                args={"expected_main_revision":data["main_revision"],"title":"Fixture sealed result","selected":[{"path":"report.md","role":"final_report","expected_sha256":hashlib.sha256(b"# Verified fixture").hexdigest()}]}
                if intent=="Bad result hash":args["selected"][0]["expected_sha256"]="0"*64
                if intent=="Bad result path":args["selected"][0]["path"]="../outside"
                previous=args
                out=tool("prepare_research_result",args,"proposed" if intent=="Prepare result" else "denied")
            elif stage=="proposed":
                assert data["published"] is False and data["status"]=="pending_owner_review"
                out="Proposal pending";stage=""
            else:raise AssertionError("Denied/unknown XML call must not return a successful result")
        else:raise AssertionError("Unexpected prompt")
        emit(dict(method="session/update",params={"sessionId":SESSION,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":out}}}))
        answer={"stopReason":"end_turn"}
    elif m=="session/close":answer={}
    else:raise ValueError(m)
    if "id" in r:emit(dict(id=r["id"],result=answer))
