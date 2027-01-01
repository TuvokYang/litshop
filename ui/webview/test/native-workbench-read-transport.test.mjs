import test from 'node:test';
import assert from 'node:assert/strict';
import {createNativeWorkbenchReadTransport,decodeNativeWorkbenchReadMessage} from '../dist/native-workbench-read-transport.js';
import {BrowserReadHost,workbenchHostMode,NATIVE_WORKBENCH_ENTRY} from '../dist/browser-host.js';
const scope='a'.repeat(64),other='b'.repeat(64),id='321e1794-9eeb-4f19-b41a-1aa1ac00c498',task='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const options=(body,signal)=>({method:body===undefined?'GET':'POST',headers:body===undefined?{Accept:'application/json','X-Litshop-Preview':'1'}:{Accept:'application/json','X-Litshop-Preview':'1','Content-Type':'application/json'},credentials:'omit',cache:'no-store',redirect:'error',...(body===undefined?{}:{body}),signal});
function fixture(){
 let receive;const sent=[];let retired=false;
 const port={subscribe(fn){receive=fn;return()=>{retired=true}},send(message){assert.deepEqual(decodeNativeWorkbenchReadMessage(message,scope),message);sent.push(message)}};
 const transport=createNativeWorkbenchReadTransport(port,scope);
 const answer=(request,data,patch={})=>receive({version:1,type:'workbench.read.reply',scope,requestId:request.requestId,route:request.route,status:200,json:JSON.stringify(data),...patch});
 return {sent,transport,answer,get retired(){return retired}};
}
const caps={version:1,readOnly:true,library:true,researchProgress:true};
const project={id,name:'Actual project',generation:'3'};
const snapshot={projectId:id,taskId:id,revision:8,taskTitle:'Actual project',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:'Actual project',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:task,title:'Task',status:'pending',todoCounts:{done:0,total:0}}]}};
test('optional owner transport uses original BrowserReadHost exact decoder and serial request lifecycle',async()=>{
 const f=fixture(),host=BrowserReadHost.nativeRead(f.transport.fetch);
 try{
  const p=host.capabilities();assert.equal(f.sent.length,1);f.answer(f.sent[0],caps);assert.deepEqual(await p,caps);
  const list=host.projects();f.answer(f.sent[1],{projects:[project],hasMore:false});assert.deepEqual(await list,{projects:[project],hasMore:false});
  const select=host.selectProject(project);assert.deepEqual(f.sent[2].body,{projectId:id,generation:'3'});
  f.answer(f.sent[2],{version:1,type:'research.snapshot',snapshot});assert.equal((await select).projectId,id);
  const first=host.library(),second=host.projects();assert.equal(f.sent.length,4);
  f.answer(f.sent[3],{items:[],hasMore:false});assert.deepEqual(await first,{items:[],hasMore:false});
  assert.equal(f.sent.length,5);f.answer(f.sent[4],{projects:[project],hasMore:false});await second;
  assert.deepEqual(f.sent.map(x=>x.requestId),[1,2,3,4,5]);
 }finally{f.transport.dispose()}assert(f.retired);
});
test('closed fixed-route requests reject URLs, paths, raw fields, writes and dev hot reload',async()=>{
 const f=fixture();try{
  for(const [route,body] of [
   ['https://example.com/api/preview/library'],['/api/preview/library?path=/private'],['/api/preview/../library'],
   ['/api/preview/chats/create',JSON.stringify({chatId:id})],['/api/preview/assets-version'],
   ['/api/preview/research/select',JSON.stringify({projectId:id,generation:'3',workspace:'/private'})],
   ['/api/preview/research/select',JSON.stringify({projectId:'/tmp/private',generation:'3'})],
   ['/api/preview/research/select','{"projectId":"'+id+'","generation":"3","generation":"4"}'],
   ['/api/preview/research/select','{"projectId":"'+id+'","generation":"'+ '9'.repeat(2050)+'"}'],
   ['/api/preview/library/select',JSON.stringify({itemId:id,revision:'0'})],
   ['/api/preview/research/events',JSON.stringify({projectId:id,generation:'3',revision:8,afterSequence:0})],
   ['/api/preview/research/task-details',JSON.stringify({projectId:id,generation:'3',revision:8,taskId:id})],
  ])await assert.rejects(f.transport.fetch(route,options(body)));
  await assert.rejects(f.transport.fetch('/api/preview/library',{...options(),credentials:'include'}));
  assert.equal(f.sent.length,0);
  assert.equal(decodeNativeWorkbenchReadMessage({version:1,type:'workbench.read.request',scope,requestId:1,route:'chats/create',method:'POST',body:{chatId:id}},scope),undefined);
 }finally{f.transport.dispose()}
});
test('stale, wrong-scope or unsent IDs cannot settle an active receipt; malformed exact reply rejects',async()=>{
 const f=fixture();try{
  const a=f.transport.fetch('/api/preview/library',options()),b=f.transport.fetch('/api/preview/research',options());const first=f.sent[0];
  let settled=false;a.then(()=>{settled=true},()=>{settled=true});f.answer(first,{items:[],hasMore:false},{scope:other});f.answer(first,{}, {requestId:2});await Promise.resolve();assert.equal(settled,false);
  f.answer(first,{items:[],hasMore:false});await a;assert.equal(f.sent[1].requestId,2);
  f.answer(first,{});f.answer(f.sent[1],{projects:[],hasMore:false},{route:'library'});await assert.rejects(b);assert.equal(f.sent[2].type,'workbench.read.cancel');
  const c=f.transport.fetch('/api/preview/library',options());f.answer(f.sent[3],{}, {json:'x'.repeat(1024*1024+1)});await assert.rejects(c);
  const host=BrowserReadHost.nativeRead(f.transport.fetch),d=host.capabilities();f.answer(f.sent.at(-1),{...caps,independentChatCreate:true});await assert.rejects(d);
 }finally{f.transport.dispose()}
});
test('cancelled queued or active read never reuses an ID; teardown revokes and ignores late reply',async()=>{
 const f=fixture(),c=new AbortController(),queued=new AbortController();
 const a=f.transport.fetch('/api/preview/library',options(undefined,c.signal)),b=f.transport.fetch('/api/preview/research',options(undefined,queued.signal));
 queued.abort();await assert.rejects(b);assert.equal(f.sent.length,1);
 const d=f.transport.fetch('/api/preview/research',options());c.abort();await assert.rejects(a);
 assert.deepEqual(f.sent.map(x=>[x.type,x.requestId]),[['workbench.read.request',1],['workbench.read.cancel',1],['workbench.read.request',3]]);
 f.answer(f.sent[0],{items:[],hasMore:false});f.transport.dispose();await assert.rejects(d);assert(f.retired);assert.equal(f.sent.at(-1).requestId,3);
 await assert.rejects(f.transport.fetch('/api/preview/library',options()));assert.equal(f.sent.length,4);
});
test('bounded queue, opaque native error and raw reply decoder remain fail-closed',async()=>{
 const f=fixture();const pending=Array.from({length:8},()=>f.transport.fetch('/api/preview/library',options()));
 try{
  await assert.rejects(f.transport.fetch('/api/preview/library',options()));
  f.answer(f.sent[0],{privatePath:'/host/private'},{status:409});const denied=await pending.shift();assert.equal(denied.status,409);assert.deepEqual(await denied.json(),{});
  f.answer(f.sent.at(-1),{}, {json:'not-json'});await assert.rejects(pending.shift());
 }finally{const settled=Promise.allSettled(pending);f.transport.dispose();assert((await settled).every(r=>r.status==='rejected'))}
});

test('private mapped custom protocol uses the same original fetch decoder and restrictive native policy',async()=>{
 assert.equal(workbenchHostMode(NATIVE_WORKBENCH_ENTRY),'native-read');
 for(const alias of ['https://litshop.localhost/browser.html?x=1','https://litshop.localhost/browser.html#x','https://litshop.localhost/preview.html','https://litshop.localhost:443/browser.html','https://litshop.localhost:444/browser.html','http://litshop.localhost/browser.html','https://user@litshop.localhost/browser.html','litshop://localhost/browser.html'])assert.equal(workbenchHostMode(alias),undefined);
 assert.equal(workbenchHostMode('http://127.0.0.1:4173/browser.html'),'browser-preview');
 const original=globalThis.fetch,calls=[];
 globalThis.fetch=async function(url,init){
  assert.equal(this,globalThis);calls.push(url);assert.equal(init.credentials,'omit');assert.equal(init.redirect,'error');assert.equal(init.headers['X-Litshop-Preview'],'1');
  if(url.endsWith('/capabilities'))return Response.json(caps);
  if(url.endsWith('/research'))return Response.json({projects:[project],hasMore:false});
  if(url.endsWith('/research/select'))return Response.json({version:1,type:'research.snapshot',snapshot});
  throw Error('Unexpected custom protocol route');
 };
 try{
  const host=BrowserReadHost.nativeRead();
  assert.equal(host.hostMode,'native-read');assert.deepEqual(await host.capabilities(),caps);await host.projects();assert.equal((await host.selectProject(project)).projectId,id);
  await assert.rejects(host.assetsVersion());await assert.rejects(host.createIndependentChat(id));
  assert.deepEqual(calls,['/api/preview/capabilities','/api/preview/research','/api/preview/research/select']);
 }finally{globalThis.fetch=original}
 const unsafe=BrowserReadHost.nativeRead(async()=>Response.json({...caps,independentChatRead:true,independentChatCreate:true}));
 await assert.rejects(unsafe.capabilities());
 const preview=new BrowserReadHost(async()=>Response.json({...caps,independentChatRead:true,independentChatCreate:true}));
 assert.equal((await preview.capabilities()).independentChatCreate,true,'existing explicit development preview remains unchanged');
});
