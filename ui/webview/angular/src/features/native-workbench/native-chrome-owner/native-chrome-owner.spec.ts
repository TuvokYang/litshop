import {afterEach,describe,expect,it,vi} from 'vitest';
import {NativeChromeOwner,type NativeChromeHandlers} from './native-chrome-owner.js';
import {connectNativeWorkbenchMenu,WorkbenchMenuDispatcher,type NativeWorkbenchMenuCapability} from './native-menu-contract.js';
import {NativeNotificationInbox,decodeNativeNotificationSnapshot,type NativeNotificationIntent,type NativeNotificationSnapshot,type NativeNotificationPort} from './native-notification-contract.js';

type Listener=(event:{data:unknown})=>void;
class Physical{
 readonly sent:unknown[]=[];
 readonly listeners=new Set<Listener>();
 postMessage(message:unknown):void{this.sent.push(message);}
 addEventListener(_type:'message',listener:Listener):void{this.listeners.add(listener);}
 removeEventListener(_type:'message',listener:Listener):void{this.listeners.delete(listener);}
 emit(data:unknown):void{for(const listener of [...this.listeners])listener({data});}
}
const device=(port:Physical,URL='https://litshop.localhost/browser.html',top=true)=>{
 const win:{chrome:{webview:Physical};top?:object}={chrome:{webview:port}};win.top=top?win:{};
 return {win:win as unknown as Window,doc:{URL} as Document};
};
const binding='1'.repeat(64),scope='a'.repeat(64),epoch='7';
const capability=(actions:NativeWorkbenchMenuCapability['actions'],revision=1):NativeWorkbenchMenuCapability=>({version:1,binding,revision,actions});
const event=(cap:NativeWorkbenchMenuCapability)=>({version:1,type:'workbench.menu.capability',capability:cap});
const rows=(v:ReturnType<NativeChromeOwner['present']>)=>v?.sections.flatMap(section=>section.groups.flat())??[];
const err={id:'18446744073709551615',source:'library' as const,severity:'error' as const,code:'native-error' as const,time:1700000001000,unread:true};
const warning={id:'0',source:'index' as const,severity:'warning' as const,code:'clear-index-warning' as const,time:null,unread:true};
const snapshot=(revision:number,patch:Partial<NativeNotificationSnapshot>={}):NativeNotificationSnapshot=>({version:1,scope,epoch,revision:String(revision),open:false,muted:false,badge:'error',transientId:err.id,entries:[err,warning],...patch});
const push=(port:Physical,s:NativeNotificationSnapshot,id:number|null=null)=>port.emit({version:1,type:'workbench.notify.snapshot',requestId:id,snapshot:s});
function handlers(settings=false){
 const local={'show-library':vi.fn(),'show-research':vi.fn(),'toggle-inspector':vi.fn(),'agent-settings':vi.fn()},created=vi.fn();
 return {local,settingsReadable:()=>settings,independentCreated:created} satisfies NativeChromeHandlers;
}
const owners:NativeChromeOwner[]=[];
function prepare(port:Physical):NativeChromeOwner{
 const {win,doc}=device(port),owner=NativeChromeOwner.prepare(win,doc)!;owners.push(owner);return owner;
}
describe('actual private native chrome owner',()=>{
 afterEach(()=>{for(const owner of owners.splice(0))owner.dispose();});
 it('rejects browser/iframe and only exposes canonical read navigation until physical capability arrives',()=>{
  const port=new Physical();
  for(const host of [device(port,'http://127.0.0.1/browser.html'),device(port,'https://litshop.localhost/browser.html',false)])expect(NativeChromeOwner.prepare(host.win,host.doc)).toBeUndefined();
  expect(port.listeners.size).toBe(0);
  const owner=prepare(port),local=handlers();expect(owner.start(local)).toBe(true);
  const empty=owner.present('library')!;
  expect(empty.actions).toEqual(['show-library','toggle-inspector','show-research']);
  expect(rows(empty).some(r=>r.action==='reopen-library')).toBe(false);
  expect(owner.notifications()).toMatchObject({available:false,badge:undefined,history:[]});
  expect(owner.activate(empty,'show-library')).toBe(true);expect(local.local['show-library']).toHaveBeenCalledOnce();
  expect(owner.activate(empty,'show-library')).toBe(false);expect(port.sent).toEqual([]);
 });
 it('preserves authoritative Chinese menu groups and capability gating; denies synthetic native gestures and stale menu presentations',()=>{
  const port=new Physical(),owner=prepare(port),local=handlers();owner.start(local);
  expect(owner.requestMenu()).toBe(true);
  expect(port.sent.at(-1)).toEqual({version:1,type:'workbench.menu.read'});
  port.emit(event(capability(['open-library-folder','settings','new-independent-chat'])));
  const current=owner.present('research')!;
  expect(current.sections.map(section=>section.label)).toEqual(['文件','编辑','视图','工具','帮助']);
  expect(rows(current).find(row=>row.action==='open-library-folder')).toMatchObject({label:'打开文献库文件夹',enabled:true});
  expect(rows(current).find(row=>row.action==='batch-edit')?.enabled).toBe(false);
  expect(current.actions).toEqual(['open-library-folder','show-library','show-research','settings']);
  expect(owner.activate(current,'open-library-folder',new MouseEvent('click'))).toBe(false);
  expect(owner.activate(current,'open-library-folder',{isTrusted:true} as Event)).toBe(false);
  const token=owner.presentIndependentCreate('research')!;
  expect(token).toBeDefined();expect(owner.createIndependent(token,new MouseEvent('click'))).toBe(false);
  port.emit({version:1,type:'workbench.menu.clear'});
  expect(owner.activate(current,'show-library')).toBe(false);
  expect(owner.present('research')?.actions).toEqual(['show-library','show-research']);
  expect(port.sent.filter(m=>(m as {type:string}).type==='workbench.menu.intent')).toHaveLength(0);
 });
 it('uses the exact existing physical menu request scope once, rejects replay and handles actual create notification only as catalog invalidation',()=>{
  const port=new Physical(),{win,doc}=device(port),created=vi.fn(),transport=connectNativeWorkbenchMenu(win,doc,()=>{},created)!;
  const dispatcher=new WorkbenchMenuDispatcher(handlers().local,transport,true);
  try{
   transport.request();port.emit(event(capability(['open-library-folder','new-independent-chat'])));
   const old=dispatcher.present('zh-CN','research');
   expect(dispatcher.dispatch(old,'open-library-folder')).toBe(true);
   expect(port.sent.at(-1)).toEqual({version:1,type:'workbench.menu.intent',binding,revision:1,requestId:1,action:'open-library-folder'});
   expect(dispatcher.dispatch(old,'open-library-folder')).toBe(false);
   transport.request();port.emit(event(capability(['open-library-folder'],1)));
   expect(dispatcher.present('zh-CN','research').sections.flatMap(s=>s.groups.flat()).find(r=>r.action==='open-library-folder')?.enabled).toBe(false);
   transport.request();port.emit(event(capability(['new-independent-chat'],2)));
   const token=dispatcher.presentIndependentCreate('research');expect(token).toBeDefined();
   expect(dispatcher.dispatchIndependentCreate(token!)).toBe(true);
   expect(port.sent.at(-1)).toMatchObject({type:'workbench.menu.intent',requestId:2,revision:2,action:'new-independent-chat'});
   port.emit({version:1,type:'workbench.independent.created',id:'forged'});expect(created).not.toHaveBeenCalled();
   port.emit({version:1,type:'workbench.independent.created'});expect(created).toHaveBeenCalledOnce();
  }finally{transport.dispose();}
 });
 it('retains actual pre-bootstrap notification, real source/opaque ids, and clear/reconnect semantics; no synthetic action',async()=>{
  const port=new Physical(),owner=prepare(port);
  push(port,snapshot(1),71);expect(owner.notifications().available).toBe(false);
  push(port,snapshot(1));expect(owner.notifications().available).toBe(false);
  owner.start(handlers());expect(owner.notifications().badge).toBe('error');
  expect(port.sent.at(-1)).toEqual({version:1,type:'workbench.notify.read',requestId:1});
  push(port,snapshot(1),1);await Promise.resolve();
  expect(owner.notifications().history.map(row=>row.id)).toEqual([err.id,warning.id]);
  expect(owner.notifications().history[1]?.source).toBe('索引');expect(owner.notifications().history[1]?.time).toBe('—');
  owner.setLocale('en-US');expect(owner.notifications().history[1]?.source).toBe('Index');
  expect(await owner.notification({kind:'clear'},new MouseEvent('click'))).toBe(false);
  expect(port.sent).toHaveLength(1);
  port.emit({version:1,type:'workbench.notify.clear'});expect(owner.notifications().available).toBe(false);
  push(port,snapshot(1));expect(owner.notifications().available).toBe(false);
  expect(port.sent.at(-1)).toEqual({version:1,type:'workbench.notify.read',requestId:2});
  push(port,snapshot(1),2);await Promise.resolve();await Promise.resolve();
  expect(owner.notifications().available).toBe(true);expect(owner.notifications().badge).toBe('error');
  push(port,snapshot(9,{scope:'b'.repeat(64)}));expect(owner.notifications().history.length).toBe(2);
  owner.dispose();expect(port.listeners.size).toBe(0);
 });
 it('native notification exact revision request has no optimistic change and rejects foreign or raw unsafe records',async()=>{
  expect(decodeNativeNotificationSnapshot(snapshot(1,{entries:[{...err,message:'private'}] as unknown as NativeNotificationSnapshot['entries']}),scope,epoch)).toBeUndefined();
  let resolve:(v:unknown)=>void=()=>{},listener:(v:unknown)=>void=()=>{};const requests:NativeNotificationIntent[]=[];
  const port:NativeNotificationPort={scope,epoch,read:async()=>snapshot(1),subscribe(fn){listener=fn;return()=>{};},action(intent){requests.push(intent);return new Promise(r=>resolve=r);}};
  const inbox=new NativeNotificationInbox(port,()=>{});
  try{
   await inbox.start();const pending=inbox.command({kind:'toggle'});expect(inbox.pending).toBe(true);expect(inbox.open).toBe(false);
   expect(requests).toEqual([{version:1,scope,epoch,revision:'1',command:{kind:'toggle'}}]);expect(await inbox.command({kind:'clear'})).toBe(false);
   listener(snapshot(9,{scope:'b'.repeat(64)}));expect(inbox.open).toBe(false);
   resolve(snapshot(2,{open:true,badge:'normal',transientId:null,entries:[{...err,unread:false},{...warning,unread:false}]}));
   expect(await pending).toBe(true);expect(inbox.open).toBe(true);expect(inbox.badge).toBe('normal');
   expect(await inbox.command({kind:'remove',id:'123'})).toBe(false);expect(requests).toHaveLength(1);
  }finally{inbox.dispose();}
 });
});
