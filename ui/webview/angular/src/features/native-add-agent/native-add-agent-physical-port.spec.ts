import {describe,it,expect,vi} from 'vitest';
import {NATIVE_ADD_AGENT_URL,prepareNativeAddAgentPort} from './native-add-agent-physical-port';
import type {NativeAddAgentIntent,NativeAddAgentSnapshot} from './native-add-agent-contract';
const binding='a'.repeat(64),scope='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',requestId='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const snap:NativeAddAgentSnapshot={version:1,scope,revision:1,preset:'custom',status:'manual',pathState:'file',name:'Agent',argumentCount:0,recognized:[],
 commands:{browseFile:true,browseFolder:true,nativeDetails:true,apply:true,cancel:true}};
const ready={version:1,type:'add.agent.owner.ready',binding,scope};
const answer=(id:number,snapshot:unknown=snap)=>({version:1,type:'add.agent.owner.snapshot',binding,requestId:id,snapshot});
const click:NativeAddAgentIntent={version:1,scope,expectedRevision:1,requestId,command:{kind:'browse_file',name:'My title'}};
function fixture(url=NATIVE_ADD_AGENT_URL,embedded=false){
 let callback:((event:{data:unknown})=>void)|undefined;
 const webview={postMessage:vi.fn(),addEventListener:vi.fn((_event:string,fn:typeof callback)=>callback=fn),
  removeEventListener:vi.fn((_type:string,fn:typeof callback)=>{expect(fn).toBe(callback);callback=undefined})};
 const win={chrome:{webview}} as unknown as Window;Object.defineProperty(win,'top',{value:embedded?{}:win});
 const doc={URL:url,defaultView:win} as unknown as Document;
 const port=prepareNativeAddAgentPort(win,doc);
 return {webview,port,deliver:(raw:unknown)=>callback?.({data:raw})};
}
describe('Exact dedicated native Add Agent physical carrier',()=>{
 it('rejects all ordinary, aliased, other-owner and framed documents',()=>{
  for(const url of ['https://litshop.localhost/browser.html','https://litshop.localhost/settings/settings.html','https://litshop.localhost/archived-task/artifacts.html',
   'https://litshop.localhost/reader-assistant/assistant.html',NATIVE_ADD_AGENT_URL+'?x=1',NATIVE_ADD_AGENT_URL+'#x','http://127.0.0.1/add-agent/add.html','https://litshop.localhost:443/add-agent/add.html'])
   expect(fixture(url).port).toBeUndefined();
  expect(fixture(NATIVE_ADD_AGENT_URL,true).port).toBeUndefined();
 });
 it('one exact ready, actual current snapshot and spent native handoff; no post to wrong scope or reuse',async()=>{
  const f=fixture(),p=f.port!;f.deliver({...ready,extra:'deny'});expect(p.current()).toBe(false);f.deliver(ready);await p.ready();
  expect(p.scope).toBe(scope);expect(p.current()).toBe(true);
  const signal=new AbortController().signal;
  const read=p.read(signal);await vi.waitFor(()=>expect(f.webview.postMessage).toHaveBeenCalledTimes(1));
  expect(f.webview.postMessage).toHaveBeenCalledWith({version:1,type:'add.agent.owner.read',binding,requestId:1});
  f.deliver({...answer(1),binding:'b'.repeat(64)});f.deliver(answer(99));f.deliver(answer(1));expect(await read).toEqual(snap);
  await expect(p.command({...click,expectedRevision:2},signal)).rejects.toBeDefined();
  expect(f.webview.postMessage).toHaveBeenCalledTimes(1);
  const operation=p.command(click,signal);await vi.waitFor(()=>expect(f.webview.postMessage).toHaveBeenCalledTimes(2));
  expect(f.webview.postMessage).toHaveBeenLastCalledWith({version:1,type:'add.agent.owner.command',binding,requestId:2,intent:click});
  f.deliver({version:1,type:'add.agent.owner.command-result',binding,requestId:2,accepted:true});await operation;
  await expect(p.read(signal)).rejects.toBeDefined();await expect(p.command(click,signal)).rejects.toBeDefined();
  expect(f.webview.postMessage).toHaveBeenCalledTimes(2);
  f.deliver({version:1,type:'add.agent.owner.clear',binding});expect(p.current()).toBe(false);expect(f.webview.removeEventListener).toHaveBeenCalledOnce();
 });
 it('rejects private fields and equal revision mutation, retires abort and late owner messages',async()=>{
  const f=fixture(),p=f.port!;f.deliver(ready);await p.ready();
  const signal=new AbortController().signal;
  const read=p.read(signal);await vi.waitFor(()=>expect(f.webview.postMessage).toHaveBeenCalledTimes(1));f.deliver(answer(1));await read;
  const changed=p.read(signal);await vi.waitFor(()=>expect(f.webview.postMessage).toHaveBeenCalledTimes(2));
  const refused=expect(changed).rejects.toBeDefined();f.deliver(answer(2,{...snap,name:'Other'}));await refused;expect(p.current()).toBe(false);
  const g=fixture(),q=g.port!;g.deliver(ready);await q.ready();const c=new AbortController();
  const pending=q.read(c.signal);await vi.waitFor(()=>expect(g.webview.postMessage).toHaveBeenCalledTimes(1));const failed=expect(pending).rejects.toBeDefined();c.abort();await failed;
  g.deliver(answer(1,{...snap,program:'/private'}));expect(q.current()).toBe(false);
  await expect(q.read(signal)).rejects.toBeDefined();expect(g.webview.postMessage).toHaveBeenCalledOnce();
 });
});
