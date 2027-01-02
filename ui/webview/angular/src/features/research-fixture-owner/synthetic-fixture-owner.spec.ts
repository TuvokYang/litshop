import {TestBed} from '@angular/core/testing';
import {By} from '@angular/platform-browser';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {decodeSyntheticView,SYNTHETIC_PROFILE,type SyntheticAgentView,type SyntheticControl,type SyntheticPhase} from '../../../../src/synthetic-agent-contract.js';
import type {ResearchSnapshot,CommandEnvelope} from '../../../../src/contracts.js';
import {ResearchComposer} from '../research-composer';
import {SyntheticFixtureOwner} from './synthetic-fixture-owner';
import {SyntheticFixtureStore} from './synthetic-fixture-store';
import {captureSyntheticFixtureTransport,SYNTHETIC_FIXTURE_TRANSPORT,SyntheticHttpError,type SyntheticFixtureTransport} from './synthetic-fixture-transport';

const id=(n:number)=>'12345678-1234-4abc-8abc-'+n.toString(16).padStart(12,'0');
const P=id(1),O=id(2),A=id(3),C=id(4),E=id(5);
function projection(revision:number,phase:SyntheticPhase,extra:Partial<ResearchSnapshot>={}):SyntheticAgentView{
 const connected=phase!=='disconnected',session={ownerSession:O,projectId:P,viewId:id(20+revision),projectGeneration:'1',profileId:A,runtimeRevision:String(revision-1),...(connected?{conversationId:C,sessionEpoch:E}:{}),...(phase==='running'?{activeTurn:'1'}:{})};
 const snapshot:ResearchSnapshot={projectId:P,taskId:connected?C:O,revision,taskTitle:'Synthetic ACP acceptance',role:'coordinator',status:phase==='running'?'running':phase==='closed'?'completed':'pending',todos:[],messages:[],canSend:phase==='ready',canStop:phase==='running',canAttach:false,queueModes:[],queue:[],attachments:[],agents:{choices:[{id:A,label:SYNTHETIC_PROFILE}],selectable:!connected,...(connected?{currentId:A}:{})},...extra};
 const view={version:1 as const,session,phase,workerReaped:phase==='closed',historyTruncated:false,archiveFailed:false,snapshot};
 expect(decodeSyntheticView(view)).toBeDefined();
 return view;
}
const receipt=(c:SyntheticControl)=>({requestId:c.requestId,accepted:true});
const input=(node:HTMLTextAreaElement,text:string)=>{node.value=text;node.dispatchEvent(new Event('input',{bubbles:true}));};
const sleep=(n:number)=>new Promise<void>(r=>setTimeout(r,n));
async function setup(request:SyntheticFixtureTransport['request'],available=true){
 const calls:(SyntheticControl|undefined)[]=[];
 TestBed.configureTestingModule({imports:[SyntheticFixtureOwner],providers:[{provide:SYNTHETIC_FIXTURE_TRANSPORT,useValue:{available,request:(c:SyntheticControl|undefined,s:AbortSignal)=>{calls.push(c);return request(c,s)}}}]});
 const f=TestBed.createComponent(SyntheticFixtureOwner),root:HTMLElement=f.nativeElement;
 await f.whenStable();f.detectChanges();
 const store=f.debugElement.injector.get(SyntheticFixtureStore);
 const composer=()=>f.debugElement.query(By.directive(ResearchComposer)).componentInstance as ResearchComposer;
 const button=(label:string)=>root.querySelector<HTMLButtonElement>('button[aria-label="'+label+'"]')!;
 const area=()=>root.querySelector<HTMLTextAreaElement>('textarea')!;
 async function settle(){await Promise.resolve();await f.whenStable();f.detectChanges();}
 return {f,root,store,calls,composer,button,area,settle};
}
afterEach(()=>TestBed.resetTestingModule());

describe('isolated synthetic ACP fixture owner',()=>{
 it('real Angular agent chooser, send and stop use exact current views; no fabricated task graph or model',async()=>{
  let serial=0;
  const x=await setup(async c=>{
   if(c?.operation==='connect')return {view:projection(++serial,'ready')};
   if(c?.operation==='send')return {view:projection(++serial,'running',{messages:[{id:'turn:1:user',kind:'user',text:c.text!},{id:'turn:1:assistant',kind:'assistant',text:'[Synthetic ACP fixture] '+c.text!}],submissionResult:receipt(c),stats:{rounds:1}}),admittedTurn:'1'};
   if(c?.operation==='stop')return {view:projection(++serial,'ready',{stats:{rounds:1}})};
   if(c?.operation==='close')return {view:projection(++serial,'closed')};
   return projection(++serial,'disconnected');
  });
  expect(x.root.querySelector('lit-research-graph')).toBeNull();expect(x.root.textContent).toContain('非真实模型');
  expect(x.button('Agent').disabled).toBe(false);
  x.button('Agent').click();await x.settle();
  const choose=Array.from(x.root.querySelectorAll<HTMLButtonElement>('button[role=menuitem]')).find(b=>b.textContent===SYNTHETIC_PROFILE)!;
  choose.click();await x.settle();
  expect(x.calls[1]).toMatchObject({operation:'connect',viewRevision:1,session:{ownerSession:O,viewId:id(21)}});
  input(x.area(),'中文输入');await x.settle();x.button('发送').click();await x.settle();
  expect(x.calls[2]).toMatchObject({operation:'send',viewRevision:2,text:'中文输入',session:{viewId:id(22),conversationId:C,sessionEpoch:E}});
  expect(x.area().value).toBe('');expect(x.root.textContent).toContain('[Synthetic ACP fixture] 中文输入');
  x.button('暂停').click();await x.settle();
  expect(x.calls[3]).toMatchObject({operation:'stop',viewRevision:3,session:{activeTurn:'1',viewId:id(23)}});
  const close=x.root.querySelector<HTMLButtonElement>('#agent-close')!;close.click();await x.settle();
  expect(x.calls[4]).toMatchObject({operation:'close',viewRevision:4});
  expect(x.store.retired()).toBe(true);expect(x.root.querySelector('.synthetic-input')?.hasAttribute('inert')).toBe(true);
  expect(x.calls).toHaveLength(5);
 });
 it('known 409 refreshes exact owner once, preserves unsent draft and never automatically repeats',async()=>{
  let serial=0,first=true;
  const x=await setup(async c=>{
   if(c?.operation==='send'&&first){first=false;throw new SyntheticHttpError(409);}
   if(c?.operation==='send')return {view:projection(++serial,'ready',{submissionResult:receipt(c),stats:{rounds:1}}),admittedTurn:'1'};
   return projection(++serial,'ready');
  });
  input(x.area(),'保留草稿');await x.settle();x.button('发送').click();await x.settle();
  expect(x.calls.map(c=>c?.operation??'status')).toEqual(['status','send','status']);
  expect(x.area().value).toBe('保留草稿');expect(x.root.textContent).toContain('状态已更新，请重试');
  expect(x.button('发送').disabled).toBe(false);x.button('发送').click();await x.settle();
  expect(x.calls[3]).toMatchObject({operation:'send',viewRevision:2,text:'保留草稿'});
  expect(x.area().value).toBe('');
 });
 it('unknown delivery freezes composer without changing confirmed snapshot, and rejects unsafe/oversize commands locally',async()=>{
  const x=await setup(async c=>{if(c)throw new SyntheticHttpError(503);return projection(1,'ready');});
  const old=x.store.snapshot()!;
  const intent:CommandEnvelope={version:1,type:'research.intent',projectId:P,taskId:C,expectedRevision:1,requestId:'fixture-1',command:{kind:'submit',text:'测'.repeat(1366)}};
  expect(x.store.send(intent)).toBe(false);expect(x.store.send({...intent,command:{kind:'pick_attachment'}})).toBe(false);
  expect(x.calls).toHaveLength(1);
  input(x.area(),'still here');await x.settle();x.button('发送').click();await x.settle();
  expect(x.store.snapshot()).toBe(old);expect(x.area().value).toBe('still here');
  expect(x.store.retired()).toBe(true);expect(x.root.textContent).toContain('操作结果未确认');
  expect(x.store.send({...intent,command:{kind:'submit',text:'again'}})).toBe(false);
  expect(x.calls).toHaveLength(2);
 });
 it('stale response from a different actor freezes without publishing; destroy aborts pending GET',async()=>{
  const x=await setup(async c=>!c?projection(1,'ready'):{view:{...projection(2,'ready',{submissionResult:receipt(c)}),session:{...projection(2,'ready').session,ownerSession:id(901)}},admittedTurn:'1'});
  input(x.area(),'hello');await x.settle();x.button('发送').click();await x.settle();
  expect(x.store.snapshot()?.revision).toBe(1);expect(x.store.retired()).toBe(true);
  x.f.destroy();TestBed.resetTestingModule();
  let captured:AbortSignal|undefined;
  const y=await setup((_c,s)=>{captured=s;return new Promise(()=>{});});
  y.f.destroy();expect(captured?.aborted).toBe(true);
 });
 it('polls real active projection then stops once ready, never replays prior command',async()=>{
  let n=0;
  const x=await setup(async()=>projection(++n,n===1?'opening':'ready'));
  await sleep(240);await x.settle();expect(x.store.snapshot()?.revision).toBe(2);
  await sleep(240);expect(x.calls).toHaveLength(2);expect(x.calls.every(c=>c===undefined)).toBe(true);
 });
 it('missing fixture authority sends no request',async()=>{
  const x=await setup(async()=>{throw Error('unexpected request')},false);expect(x.calls).toHaveLength(0);expect(x.store.retired()).toBe(true);expect(x.root.textContent).toContain('需要独立验收会话');
 });
});

describe('isolated synthetic HTTP request boundary',()=>{
 const token='a'.repeat(64);
 const fakeWindow=(href:string)=>{
  const url=new URL(href);const replaceState=vi.fn();
  return {location:{href:url.href,pathname:url.pathname,hash:url.hash},history:{replaceState}};
 };
 it('scrubs fragment and sends only exact original endpoints and header, no credential storage or redirect',async()=>{
  const owner=fakeWindow('http://127.0.0.1:4312/#'+token);
  const sender=vi.fn(async()=>new Response(JSON.stringify(projection(1,'disconnected')),{headers:{'Content-Type':'application/json'}})) as unknown as typeof fetch;
  const t=captureSyntheticFixtureTransport(owner,sender);expect(t.available).toBe(true);
  expect(owner.history.replaceState).toHaveBeenCalledWith(null,'','/');
  await t.request(undefined,new AbortController().signal);
  expect(sender).toHaveBeenCalledWith('/api/synthetic-agent/status',expect.objectContaining({method:'GET',credentials:'omit',redirect:'error',cache:'no-store',headers:{Authorization:'Bearer '+token,'X-Litshop-Synthetic':'1',Accept:'application/json'}}));
  const command:SyntheticControl={session:projection(1,'disconnected').session,viewRevision:1,requestId:'fixture-1',operation:'connect'};
  await t.request(command,new AbortController().signal);
  expect(sender).toHaveBeenLastCalledWith('/api/synthetic-agent/control',expect.objectContaining({method:'POST',body:JSON.stringify(command)}));
  await expect(t.request({...command,operation:'execute'} as unknown as SyntheticControl,new AbortController().signal)).rejects.toMatchObject({status:400});
  expect(sender).toHaveBeenCalledTimes(2);
 });
 it('rejects off-loopback, invalid token, invalid JSON/MIME and oversized result',async()=>{
  const sender=vi.fn(async()=>new Response('no',{headers:{'Content-Type':'text/html'}})) as unknown as typeof fetch;
  for(const href of ['https://127.0.0.1:4312/#'+token,'http://localhost:4312/#'+token,'http://127.0.0.1:4312/#bad','http://127.0.0.1:4312/other#'+token]){
   const owner=fakeWindow(href),t=captureSyntheticFixtureTransport(owner,sender);
   expect(t.available).toBe(false);await expect(t.request(undefined,new AbortController().signal)).rejects.toMatchObject({status:403});
  }
  expect(sender).not.toHaveBeenCalled();
  const owner=fakeWindow('http://127.0.0.1:4312/#'+token),t=captureSyntheticFixtureTransport(owner,sender);
  await expect(t.request(undefined,new AbortController().signal)).rejects.toMatchObject({status:503});
  const large=captureSyntheticFixtureTransport(owner,async()=>new Response('x'.repeat(512*1024+1),{headers:{'Content-Type':'application/json'}}));
  await expect(large.request(undefined,new AbortController().signal)).rejects.toMatchObject({status:503});
 });
});
