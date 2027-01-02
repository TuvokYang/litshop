import {describe,expect,it,vi} from 'vitest';
import {NATIVE_READER_ASSISTANT_URL,NATIVE_READER_ASSISTANT_UNCHANGED,prepareNativeReaderAssistantPort} from './reader-assistant-physical-port';
const scope='1a244cd0-c3a8-4a79-a6ca-72d69b9169de',binding='a'.repeat(64);
const snapshot={version:1,scope,revision:'1',purpose:'conversation',source:{kind:'pdf',page:3},selectedText:'real owner text',messages:[],question:null,answer:null,phase:'ready',commands:{send:true,stop:false,summarize:false,retrySave:false,settings:false,review:null},review:null,continuationNotice:null,context:null,cached:false,saved:false};
function fixture(url=NATIVE_READER_ASSISTANT_URL,embedded=false){
 let listener:((event:{data:unknown})=>void)|undefined;
 const wire={postMessage:vi.fn(),addEventListener:vi.fn((_type:string,l:typeof listener)=>{listener=l;}),removeEventListener:vi.fn(()=>{listener=undefined;})};
 const w={chrome:{webview:wire},top:null as unknown};
 w.top=embedded?{}:w;
 const doc={URL:url,defaultView:w};
 const port=prepareNativeReaderAssistantPort(w as unknown as Window,doc as unknown as Document);
 const deliver=(data:unknown)=>listener?.({data});
 return {port,wire,deliver};
}
const tick=()=>Promise.resolve();
describe('exact physical reader assistant document',()=>{
 it('does not acquire transport from workbench, settings, ordinary URL or iframe',()=>{
   for(const url of ['https://litshop.localhost/browser.html','https://litshop.localhost/settings/settings.html','http://localhost:4174/assistant.html'])expect(fixture(url).port).toBeUndefined();
   expect(fixture(NATIVE_READER_ASSISTANT_URL,true).port).toBeUndefined();
 });
 it('reads exact host projection, reuses only unchanged result, settles precise command',async()=>{
   const {port,wire,deliver}=fixture();
   expect(port).toBeDefined();const p=port!;
   deliver({version:1,type:'reader.assistant.owner.ready',binding,scope});await p.ready();expect(p.scope).toBe(scope);
   const signal=new AbortController().signal;
   const read=p.read(signal);await tick();
   expect(wire.postMessage).toHaveBeenCalledWith({version:1,type:'reader.assistant.owner.read',binding,requestId:1});
   deliver({version:1,type:'reader.assistant.owner.snapshot',binding:'b'.repeat(64),requestId:1,snapshot});
   deliver({version:1,type:'reader.assistant.owner.snapshot',binding,requestId:1,snapshot});
   expect(await read).toEqual(snapshot);
   const unchanged=p.read(signal);await tick();await tick();
   deliver({version:1,type:'reader.assistant.owner.unchanged',binding,requestId:2});expect(await unchanged).toBe(NATIVE_READER_ASSISTANT_UNCHANGED);
   const command={version:1 as const,scope,revision:'1',command:{kind:'send' as const,question:'Question'}};
   const sent=p.command(command,signal);await tick();await tick();
   expect(wire.postMessage).toHaveBeenLastCalledWith({version:1,type:'reader.assistant.owner.command',binding,requestId:3,intent:command});
   deliver({version:1,type:'reader.assistant.owner.command-result',binding,requestId:3,accepted:true});await sent;
   deliver({version:1,type:'reader.assistant.owner.clear',binding});
   expect(p.current()).toBe(false);await expect(p.read(signal)).rejects.toThrow();
   expect(wire.removeEventListener).toHaveBeenCalledTimes(1);
 });
 it('malformed matching response permanently retires; no late or guessed owner',async()=>{
   const {port:p,deliver}=fixture();expect(p).toBeDefined();
   deliver({version:1,type:'reader.assistant.owner.ready',binding,scope});await p!.ready();
   const pending=p!.read(new AbortController().signal);const rejected=expect(pending).rejects.toThrow();await tick();
   deliver({version:1,type:'reader.assistant.owner.snapshot',binding,requestId:1,snapshot:{...snapshot,profile:'secret'}});
   await rejected;expect(p!.current()).toBe(false);
   deliver({version:1,type:'reader.assistant.owner.ready',binding:'b'.repeat(64),scope});
   expect(p!.current()).toBe(false);
 });
});
