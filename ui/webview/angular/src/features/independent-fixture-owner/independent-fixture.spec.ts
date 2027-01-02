import {TestBed} from '@angular/core/testing';
import {COMPOSITION_BUFFER_MODE} from '@angular/forms';
import {afterEach,describe,expect,it,vi} from 'vitest';
import type {IndependentFixtureView,IndependentFixtureControl} from '../../../../src/independent-agent-contract.js';
import {acquireIndependentFixturePort,decodeFixtureReceipt,INDEPENDENT_FIXTURE_PORT,FixtureHttpError,type IndependentFixturePort,type IndependentFixtureReceipt} from './independent-fixture-port';
import {IndependentFixtureStore} from './independent-fixture-store';
import {IndependentFixture} from './independent-fixture';

const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),chatId=id(1),epoch=id(2);
type Message={human:boolean;text:string};
function fixture(viewNumber:number,phase:IndependentFixtureView['phase'],history:Message[]=[],revision=1,overrides:Partial<IndependentFixtureView>={}):IndependentFixtureView{
 const reaped=phase==='disconnected'||phase==='closed'||phase==='failed',connected=!reaped;
 return {viewId:id(viewNumber+10),phase,outcome:'unspecified',canStart:reaped,canSend:phase==='ready',canStop:phase==='running',canClose:phase==='ready'||phase==='running',archiveFailed:false,workerReaped:reaped,
  ...(connected||phase==='closed'?{epoch}:{}),...(phase==='running'?{activeText:'**Live**'}:{}),
  history:[{summary:{id:chatId,title:'实际会话',revision:String(revision),messageCount:history.length,workspaceReady:true},
   chunks:history.map((m,i)=>({messageIndex:i,byteOffset:0,human:m.human,text:m.text,messageComplete:true}))}],...overrides};
}
const receipt=(send=false):IndependentFixtureReceipt=>({accepted:true,historyPersisted:true,...(send?{admittedTurn:'1'}:{})});
const token='a'.repeat(64);
function windowFixture(fetcher:typeof fetch,location='http://127.0.0.1:4174/#'+token){
 const url=new URL(location),replaced:string[]=[],listeners=new Map<string,()=>void>();
 const win={top:undefined as unknown,location:url,history:{replaceState:(_state:unknown,_title:string,path:string)=>{replaced.push(path);url.hash='';url.search='';}},fetch:fetcher,
  addEventListener:(name:string,fn:()=>void)=>listeners.set(name,fn),removeEventListener:(name:string,fn:()=>void)=>{if(listeners.get(name)===fn)listeners.delete(name);} };
 win.top=win;
 return {win:win as unknown as Window,replaced,listeners,url};
}
afterEach(()=>{TestBed.resetTestingModule();vi.useRealTimers();});
describe('Exact isolated fixture HTTP port',()=>{
 it('strips the real-format private token synchronously, posts only current held view and exact operation, rejects replay and disposes',async()=>{
  const calls:{url:string;init:RequestInit|undefined}[]=[];let view=fixture(1,'ready');
  const w=windowFixture(async(input,init)=>{
   const url=String(input);calls.push({url,init});
   expect(init?.credentials).toBe('omit');expect(init?.redirect).toBe('error');expect(init?.cache).toBe('no-store');
   expect(new Headers(init?.headers).get('Authorization')).toBe('Bearer '+token);
   expect(new Headers(init?.headers).get('X-Litshop-Independent-Fixture')).toBe('1');
   return url.endsWith('/status')?Response.json(view):Response.json(receipt(true));
  });
  const port=acquireIndependentFixturePort(w.win)!;
  expect(w.replaced).toEqual(['/']);expect(w.url.hash).toBe('');expect(calls).toHaveLength(0);
  await expect(port.control({viewId:view.viewId,operation:'send',text:'not reviewed'})).rejects.toMatchObject({status:409});expect(calls).toHaveLength(0);
  expect(await port.status()).toEqual(view);
  await expect(port.control({viewId:id(99),operation:'send',text:'wrong'})).rejects.toMatchObject({status:409});
  await expect(port.control({viewId:view.viewId,operation:'stop'})).rejects.toMatchObject({status:409});
  await expect(port.control({viewId:view.viewId,operation:'send',text:'bad',provider:'forged'} as IndependentFixtureControl)).rejects.toMatchObject({status:400});
  expect(await port.control({viewId:view.viewId,operation:'send',text:'中文'})).toEqual(receipt(true));
  expect(calls.map(c=>c.url)).toEqual(['/api/independent-agent/status','/api/independent-agent/control']);
  expect(calls[1]!.init?.body).toBe(JSON.stringify({viewId:view.viewId,operation:'send',text:'中文'}));
  await expect(port.control({viewId:view.viewId,operation:'send',text:'replay'})).rejects.toMatchObject({status:409});
  view=fixture(2,'ready');const external=await port.status();external.canStop=true;await expect(port.control({viewId:view.viewId,operation:'stop'})).rejects.toMatchObject({status:409});
  w.listeners.get('pagehide')?.();expect(w.listeners.size).toBe(0);await expect(port.status()).rejects.toMatchObject({status:403});
 });
 it('requires private fixture entry/valid fragment and does not accept arbitrary URL or noncanonical receipt',async()=>{
  const fetcher=vi.fn(async()=>Response.json({}));
  for(const url of ['https://example.com/#'+token,'http://localhost:4174/#'+token,'http://127.0.0.1:4174/browser.html#'+token]){
   expect(acquireIndependentFixturePort(windowFixture(fetcher,url).win)).toBeUndefined();
  }
  const invalid=windowFixture(fetcher,'http://127.0.0.1:4174/#invalid');expect(acquireIndependentFixturePort(invalid.win)).toBeUndefined();expect(invalid.replaced).toEqual(['/']);
  expect(fetcher).not.toHaveBeenCalled();
  for(const v of [{accepted:true,historyPersisted:true,admittedTurn:'18446744073709551616'},{accepted:true,historyPersisted:true,admittedTurn:'0'},{accepted:true,historyPersisted:true,admittedTurn:'1',other:true}])expect(decodeFixtureReceipt(v,'send')).toBeUndefined();
  expect(decodeFixtureReceipt({accepted:true,historyPersisted:true,admittedTurn:'1'},'close')).toBeUndefined();
 });
});
function setup(port:IndependentFixturePort){TestBed.configureTestingModule({providers:[IndependentFixtureStore,{provide:INDEPENDENT_FIXTURE_PORT,useValue:port}]});return TestBed.inject(IndependentFixtureStore);}
const wait=async (predicate:()=>boolean)=>vi.waitFor(()=>expect(predicate()).toBe(true));
describe('Independent fixture state, true receipts, IME and history',()=>{
 it('real state controls start/send/stop/close/reopen, retains complete history, only admitted send clears draft',async()=>{
  let view=fixture(1,'disconnected'),serial=1;const sent:IndependentFixtureControl[]=[];
  const archive:Message[]=[];
  const port:IndependentFixturePort={
   status:async()=>view,
   control:async c=>{sent.push(c);if(c.operation==='start')view=fixture(++serial,'ready',archive,archive.length+1,{epoch:serial>=6?id(88):epoch});
    else if(c.operation==='send'){archive.push({human:true,text:c.text!});view=fixture(++serial,'running',archive,archive.length+1);}
    else if(c.operation==='stop'){archive.push({human:false,text:'Actual reply'});view=fixture(++serial,'ready',archive,archive.length+1,{outcome:'cancelled'});}
    else view=fixture(++serial,'closed',archive,archive.length+1);
    return receipt(c.operation==='send');},dispose:()=>{}
  };
  const store=setup(port);store.start();await wait(()=>store.view().ready);
  expect(store.view().phase).toBe('未连接');const disconnected=store.view().scope;
  expect(await store.dispatch(disconnected,'start')).toBe(true);expect(await store.dispatch(disconnected,'start')).toBe(false);
  store.editDraft('中文');const ready=store.view().scope;
  store.composition(true);expect(await store.dispatch(ready,'send')).toBe(false);store.composition(false);
  expect(await store.dispatch(ready,'send')).toBe(true);expect(store.view().draft).toBe('');expect(store.view().messages[0]?.text).toBe('中文');
  expect(store.view().live).not.toBeNull();expect(store.view().operation).toBe('stop');
  expect(await store.dispatch(store.view().scope,'stop')).toBe(true);expect(store.view().phase).toContain('已暂停');
  expect(await store.dispatch(store.view().scope,'close')).toBe(true);expect(store.view().phase).toContain('已关闭');
  const saved=store.view().messages.map(m=>m.text);expect(saved).toEqual(['中文','Actual reply']);
  expect(await store.dispatch(store.view().scope,'start')).toBe(true);expect(store.view().messages.map(m=>m.text)).toEqual(saved);
  expect(sent.map(m=>m.operation)).toEqual(['start','send','stop','close','start']);
 });
 it('definite stale response refreshes but never replays; uncertain transport and archive failure stop all writes',async()=>{
  let v=fixture(1,'ready'),mode:'stale'|'uncertain'='stale',disposed=false;const sent:IndependentFixtureControl[]=[];
  const store=setup({status:async()=>v,control:async c=>{sent.push(c);if(mode==='stale'){v=fixture(2,'ready');throw new FixtureHttpError(409);}throw Error('unknown');},dispose:()=>{disposed=true;}});
  store.start();await wait(()=>store.view().ready);store.editDraft('keep me');
  const old=store.view().scope;expect(await store.dispatch(old,'send')).toBe(false);
  expect(store.view().draft).toBe('keep me');expect(store.view().feedback).toBe('状态已更新，请重试');expect(sent).toHaveLength(1);
  expect(await store.dispatch(old,'send')).toBe(false);mode='uncertain';
  expect(await store.dispatch(store.view().scope,'send')).toBe(false);expect(store.view().phase).toContain('未确认');expect(store.view().draft).toBe('keep me');
  expect(disposed).toBe(true);expect(await store.refresh()).toBe(false);expect(sent).toHaveLength(2);
 });
 it('rejects mutable persisted history',async()=>{
  let v=fixture(1,'ready',[{human:true,text:'prior'}],2);const store=setup({status:async()=>v,control:async()=>receipt(),dispose:()=>{}});
  store.start();await wait(()=>store.view().ready);
  v=fixture(2,'ready',[{human:true,text:'replaced'}],2);expect(await store.refresh(store.view().scope)).toBe(false);
  expect(store.view().messages[0]?.text).toBe('prior');expect(store.view().canSend).toBe(false);
 });
 it('admitted send with failed history is explicit, clears only admitted draft, never replays',async()=>{
  const v=fixture(1,'ready');const sent:IndependentFixtureControl[]=[];
  const store=setup({status:async()=>v,control:async c=>{sent.push(c);return {accepted:true,historyPersisted:false,admittedTurn:'1'};},dispose:()=>{}});
  store.start();await wait(()=>store.view().ready);store.editDraft('admitted');
  expect(await store.dispatch(store.view().scope,'send')).toBe(false);expect(store.view().draft).toBe('');expect(store.view().phase).toContain('操作已受理');
  expect(store.view().canSend).toBe(false);expect(await store.dispatch(store.view().scope,'send')).toBe(false);expect(sent).toHaveLength(1);
 });
});
describe('Actual isolated Angular fixture chat',()=>{
 it('binds live actual HTTP fixture DTO through safe shared messages and preserves input during polling/IME',async()=>{
  let v=fixture(1,'ready'),reads=0;let resolveStatus:((v:IndependentFixtureView)=>void)|undefined;
  const sent:IndependentFixtureControl[]=[];const port:IndependentFixturePort={
   status:()=>{reads++;return reads===2?new Promise(resolve=>resolveStatus=resolve):Promise.resolve(v);},
   control:async c=>{sent.push(c);v=fixture(3,'ready',[{human:true,text:c.text!},{human:false,text:'**Answer** <img src=x onerror=alert(1)>'}],3);return receipt(true);},dispose:()=>{}
  };
  TestBed.configureTestingModule({imports:[IndependentFixture],providers:[{provide:INDEPENDENT_FIXTURE_PORT,useValue:port},{provide:COMPOSITION_BUFFER_MODE,useValue:true}]});
  const f=TestBed.createComponent(IndependentFixture),root:HTMLElement=f.nativeElement;
  f.detectChanges();await f.whenStable();f.detectChanges();await wait(()=>root.querySelector('#agent-phase')?.textContent==='就绪');
  const refreshButton=root.querySelector<HTMLButtonElement>('button[aria-label="刷新对话记录"]')!;
  await vi.waitFor(()=>{f.detectChanges();expect(refreshButton.disabled).toBe(false);});
  const area=root.querySelector<HTMLTextAreaElement>('textarea')!;area.focus();area.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
  refreshButton.click();f.detectChanges();
  await vi.waitFor(()=>expect(reads).toBe(2));expect(root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')?.disabled).toBe(true);
  area.value='真实中文';area.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'真实中文'}));
  area.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true,bubbles:true,cancelable:true}));expect(sent).toHaveLength(0);
  resolveStatus!(fixture(2,'ready'));
  await vi.waitFor(()=>{f.detectChanges();expect(root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')?.disabled).toBe(false);});
  expect(root.querySelector('textarea')).toBe(area);expect(area.value).toBe('真实中文');
  root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.click();await f.whenStable();f.detectChanges();
  await wait(()=>sent.length===1);
  expect(sent[0]).toEqual({viewId:id(12),operation:'send',text:'真实中文'});
  expect(root.querySelector('.message.api-result strong')?.textContent).toBe('Answer');expect(root.querySelector('.message.api-result img')).toBeNull();
  expect(area.value).toBe('');expect(root.textContent).toContain('非真实模型');expect(root.querySelector('.task-head')).toBeNull();
 });
});
