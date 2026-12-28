#!/usr/bin/env python3
"""Owned isolated ACP test agent; no provider/network/MCP/OS tools."""
import json
import sys
import uuid
session = str(uuid.uuid4())
cap = "litshop.researchTools"
seq = 0
turn = None
restricted = "--restricted" in sys.argv
def emit(obj):
    print(json.dumps(obj, ensure_ascii=False), flush=True)
def response(id_, data):
    emit({"jsonrpc":"2.0","id":id_,"result":data})
def call(method, params, denied=False):
    global seq
    seq += 1
    id_ = "owned-" + str(seq)
    emit({"jsonrpc":"2.0","id":id_,"method":method,
          "params":dict(params, sessionId=session, turnId=turn)})
    reply=json.loads(sys.stdin.readline())
    assert reply["id"]==id_
    if denied:
        assert "error" in reply and "result" not in reply
        return
    assert "result" in reply and "error" not in reply
    return reply["result"]
def tool(name, args, denied=False):
    r=call("_litshop/research/call",{"callId":"call-"+str(seq+1),
           "name":name,"arguments":args},denied)
    return None if denied else r["value"]
for line in sys.stdin:
    m=json.loads(line); method=m.get("method"); id_=m.get("id"); p=m.get("params",{})
    try:
        if method=="initialize":
            assert p["clientCapabilities"]["_meta"][cap]=={"version":1}
            response(id_,{"protocolVersion":1,"agentInfo":{"name":"Owned attachment fixture","version":"1"},"agentCapabilities":{"_meta":{cap:{"version":1}},"sessionCapabilities":{"systemPrompt":{}}},"authMethods":[]})
        elif method=="session/new":
            assert p["mcpServers"]==[]
            tools=p["_meta"][cap]["tools"]
            expected={"search_library","get_item","get_attachment_info","get_attachment_excerpt"}
            if not restricted: expected.add("get_verified_excerpt")
            assert {t["name"] for t in tools}==expected
            response(id_,{"sessionId":session})
        elif method=="session/prompt":
            assert p["sessionId"]==session
            turn=p["_meta"][cap]["turnId"]
            content=json.loads("\n".join(x["text"] for x in p["prompt"] if x["type"]=="text"))
            assert call("_litshop/research/list",{})["tools"]==tools
            found=tool("search_library",{"query":"Cedar"})["items"]
            assert [x["id"] for x in found]==[content["allowed"]]
            tool("get_item",{"id":content["denied"]},True)
            item=tool("get_item",{"id":content["allowed"]})
            if restricted:
                tool("get_verified_excerpt",{"id":item["id"],"expected_revision":item["revision"],"kind":"title","offset":0,"length":5},True)
                tool("add_note",{"id":item["id"],"expected_revision":item["revision"],"text":"not approved"},True)
            a=item["attachments"][0]
            assert a["sha256"]==content["sha256"]
            ident={"id":item["id"],"expected_revision":item["revision"],"attachment_id":a["id"],"version":a["version"],"sha256":a["sha256"]}
            info=tool("get_attachment_info",ident)
            assert info is not None
            excerpt=tool("get_attachment_excerpt",dict(ident,offset=0,length=content["length"]))
            assert excerpt["text"]==content["text"]
            tool("get_attachment_excerpt",dict(ident,id=content["denied"],offset=0,length=content["length"]),True)
            emit({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"NATIVE_ATTACHMENT_VERIFIED"}}}})
            response(id_,{"stopReason":"end_turn"})
        elif method=="session/close": response(id_,{})
        elif id_ is not None: emit({"jsonrpc":"2.0","id":id_,"error":{"code":-32601,"message":"unsupported"}})
    except Exception:
        if id_ is not None: emit({"jsonrpc":"2.0","id":id_,"error":{"code":-32603,"message":"owned fixture assertion failed"}})
