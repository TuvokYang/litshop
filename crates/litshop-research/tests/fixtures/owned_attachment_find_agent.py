#!/usr/bin/env python3
"""Synthetic ACP peer exercising exact source search (no MCP/fs/terminal)."""
import json,sys,hashlib
CAP='litshop.researchTools';SESSION='owned-find-fixture';seq=0
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc='2.0',**v),ensure_ascii=False),flush=True)
def reply(r,v):emit(dict(id=r['id'],result=v))
r=read();assert r['method']=='initialize';assert not r['params']['clientCapabilities'].get('fs') and not r['params']['clientCapabilities'].get('terminal');reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{CAP:{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();assert r['method']=='session/new' and r['params']['mcpServers']==[];assert [d['name'] for d in r['params']['_meta'][CAP]['tools']]==['find_attachment_text'];reply(r,dict(sessionId=SESSION))
r=read();assert r['method']=='session/prompt';turn=r['params']['_meta'][CAP]['turnId'];data=json.loads(r['params']['prompt'][0]['text']);args=data['args'];denied=data['denied'];source=data['fixture_text'].encode()
def tool(name,args,deny=False,call_id=None):
 global seq;seq+=1;emit(dict(id=seq,method='_litshop/research/call',params=dict(sessionId=SESSION,turnId=turn,callId=call_id or str(seq),name=name,arguments=args)));v=read();assert v['id']==seq and ('error' in v)==deny;return None if deny else v['result']['value']
tool('find_attachment_text',denied,True)
tool('find_attachment_text',{**args,'path':'/tmp/other'},True)
tool('find_attachment_text',{**args,'query':''},True)
tool('get_attachment_excerpt',args,True)
first=tool('find_attachment_text',args,call_id='first');assert first['verified_original'] and first['data_is_untrusted'] and first['literal_case_sensitive'] and not first['whole_attachment_coverage_claimed'];assert first['next_offset']==256 and len(first['matches'])==1 and first['matches'][0]['match_offset']==254;assert not first['remaining_selected_segment_examined']
second=tool('find_attachment_text',{**args,'offset':first['next_offset']});assert len(second['matches'])==1 and second['next_offset'] is None and second['remaining_selected_segment_examined']
for result in (first,second):
 for row in result['matches']:
  start=row['excerpt_offset'];end=start+row['excerpt_length'];assert source[start:end].decode()==row['excerpt_text'];assert hashlib.sha256(source[start:end]).hexdigest()==row['excerpt_sha256'];assert source[row['match_offset']:row['match_offset']+row['match_length']].decode()==args['query']
 assert 'PRIVATE_NOT_IN_CONTEXT' not in json.dumps(result) and 'path' not in result and 'text' not in result
# Old call ID and arbitrary byte offset inside a UTF-8 scalar rejected.
tool('find_attachment_text',args,True,call_id='first')
tool('find_attachment_text',{**args,'offset':255},True)
emit(dict(method='session/update',params=dict(sessionId=SESSION,update=dict(sessionUpdate='agent_message_chunk',content={'type':'text','text':'NATIVE_ATTACHMENT_FIND_VERIFIED'}))));reply(r,dict(stopReason='end_turn'))
