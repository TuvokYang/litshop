#!/usr/bin/env python3
"""Synthetic ACP peer requests only typed owner-reviewed same-tab handoff."""
import json,sys
CAP='litshop.researchTools';SESSION='owned-navigation-fixture';seq=0
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v):emit(dict(id=r['id'],result=v))
r=read();assert r['method']=='initialize';assert not r['params']['clientCapabilities'].get('fs') and not r['params']['clientCapabilities'].get('terminal');reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{CAP:{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();assert r['method']=='session/new' and r['params']['mcpServers']==[];assert [d['name'] for d in r['params']['_meta'][CAP]['tools']]==['list_selected_browser_links','request_selected_browser_navigation'];reply(r,dict(sessionId=SESSION))
r=read();assert r['method']=='session/prompt';turn=r['params']['_meta'][CAP]['turnId']
def tool(name,args,deny=False):
 global seq;seq+=1;emit(dict(id=seq,method='_litshop/research/call',params=dict(sessionId=SESSION,turnId=turn,callId=str(seq),name=name,arguments=args)));v=read();assert v['id']==seq and ('error' in v)==deny;return None if deny else v['result']['value']
tool('request_selected_browser_navigation',{'url':'https://other.org'},True)
tool('request_selected_browser_navigation',{'link_id':'L2'},True)
links=tool('list_selected_browser_links',{});assert links['entries']==[{'id':'L1','label':'Paper two','url':'https://example.org/papers/two'}] and not links['navigation_authority']
tool('request_selected_browser_navigation',{'link_id':'L1'},True)
result=tool('request_selected_browser_navigation',{'link_id':'L1'});assert result=={'handoff_pending':True,'navigation_verified':False,'requires_extension_owner_confirmation':True,'link_id':'L1'}
tool('request_selected_browser_navigation',{'link_id':'L1'},True)
tool('read_selected_browser_page',{'offset':0,'max_bytes':100},True)
emit(dict(method='session/update',params=dict(sessionId=SESSION,update=dict(sessionUpdate='agent_message_chunk',content={'type':'text','text':'OWNED_NAVIGATION_HANDOFF_VERIFIED'}))));reply(r,dict(stopReason='end_turn'))
