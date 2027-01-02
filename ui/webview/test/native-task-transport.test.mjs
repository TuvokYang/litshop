import test from 'node:test';
import assert from 'node:assert/strict';
import {NativeTaskTransport} from '../dist/native-task-transport.js';
import {BrowserReadHost} from '../dist/browser-host.js';

const selection={kind:'task',projectId:'a1a1a1a1-1234-4123-9123-111111111111',generation:'1',viewRevision:22,taskId:'b2b2b2b2-1234-4123-9123-222222222222',taskRevision:'4'};
const offerA='a1a1a1a1-1234-4123-9123-111111111111',offerB='b2b2b2b2-1234-4123-9123-222222222222';
const select={version:1,type:'nativeOwner.select',selection};
const snapshot=(revision,canSend=true)=>({version:1,type:'nativeOwner.snapshot',selection,projection:{revision,kind:'manual',canConnect:false,canSend,canStop:!canSend,canClose:true,canReviewTask:false,canCancelTask:false}});
const action={version:1,type:'nativeOwner.intent',revision:1,operation:'send',text:'Review the evidence'};
function harness(timeout=500){
 let active=false,listener;const sent=[],edges=[];
 const channel={postMessage:raw=>sent.push(raw),addEventListener:(_,fn)=>{listener=fn},removeEventListener:()=>{listener=undefined}};
 const transport=new NativeTaskTransport(channel,(edge,value)=>edges.push({edge,value}),()=>active,()=>{},timeout);
 return {transport,sent,edges,emit:(type,extra={})=>listener?.({data:{version:1,type:'workbench.task.'+type,...extra}}),trusted:fn=>{active=true;try{return fn()}finally{active=false}}};
}
test('trusted explicit selection requires exact final native HTTP offer, not same-row prior event',async()=>{
 const {transport:t,sent,emit,trusted}=harness();
 assert.equal(trusted(()=>t.captureSelection(selection)),undefined);
 emit('ready');const epoch=t.epoch();
 assert.equal(t.captureSelection(selection),undefined);
 const proof=trusted(()=>t.captureSelection(selection));
 const old=t.beginRead(),current=t.beginRead();old(offerA);current(offerB);
 emit('offered',{selection,offerId:offerA});
 let armed=false;const wait=t.present(epoch,selection,proof).then(x=>{armed=x;return x});
 await Promise.resolve();assert.equal(armed,false);assert.equal(t.pending(),true);
 emit('withdraw');assert.equal(t.pending(),true);assert.equal(sent.length,0);
 emit('offered',{selection,offerId:offerB});assert.equal(await wait,true);
 const result=t.select(select);
 assert.deepEqual(sent,[{version:1,type:'workbench.task.select',requestId:1,offerId:offerB,payload:select}]);
 emit('snapshot',{requestId:99,snapshot:snapshot(1)});assert.equal(t.pending(),true);
 emit('snapshot',{requestId:1,snapshot:snapshot(1)});assert.deepEqual(await result,snapshot(1));
 assert.equal(await t.select(select),undefined);
 assert.equal(await t.action(action),undefined);
 const actual=trusted(()=>t.action(action));
 assert.deepEqual(sent[1],{version:1,type:'workbench.task.intent',requestId:2,payload:action});
 assert.equal(t.beginRead(),undefined);emit('result',{requestId:2,receipt:{revision:2,outcome:'prompt_admitted'}});assert(t.pending());
 emit('result',{requestId:2,receipt:{revision:1,outcome:'prompt_admitted'}});assert.deepEqual(await actual,{revision:1,outcome:'prompt_admitted'});
 assert.equal(await trusted(()=>t.action(action)),undefined);assert.equal(sent.length,2);
 t.dispose()
});
test('late prior HTTP and offered event cannot survive clear or arm a new actor',async()=>{
 const {transport:t,sent,emit,trusted}=harness();
 emit('ready');const epoch=t.epoch(),proof=trusted(()=>t.captureSelection(selection));const complete=t.beginRead();
 emit('clear');emit('ready');complete(offerA);
 emit('offered',{selection,offerId:offerA});assert.equal(await t.present(t.epoch(),selection,proof),false);
 assert.equal(await t.select(select),undefined);
 const current=t.beginRead();current(offerB);
 emit('offered',{selection,offerId:offerB});assert.equal(await t.present(t.epoch(),selection),false);
 assert.equal(await t.select(select),undefined);assert.equal(sent.length,0);
 t.dispose()
});
test('passive actual matching snapshot cannot trigger native navigation; action timeout never retries',async()=>{
 const {transport:t,emit,sent,trusted}=harness(35);
 emit('ready');const epoch=t.epoch();t.beginRead()(offerA);
 emit('offered',{selection,offerId:offerA});emit('snapshot',{requestId:null,snapshot:snapshot(1)});
 assert.equal(await t.present(epoch,selection),false);assert.equal(sent.length,0);
 const result=trusted(()=>t.action(action));assert.equal(await result,undefined);assert.equal(sent.length,1);
 emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});
 assert.equal(await trusted(()=>t.action(action)),undefined);assert.equal(sent.length,1);
 t.dispose()
});
test('real native read-host fence carries success header once; ordinary preview cannot bind',async()=>{
 let fetched=0,blocked=false,observed=[];
 const fetcher=async()=>{fetched++;return new Response(JSON.stringify({items:[],hasMore:false}),{headers:{'Content-Type':'application/json','X-Litshop-Task-Offer':offerA}})};
 const host=BrowserReadHost.nativeRead(fetcher);
 const remove=host.bindNativeTaskReadFence(()=>blocked?undefined:id=>observed.push(id));
 await host.library();assert.deepEqual(observed,[offerA]);assert.equal(fetched,1);
 blocked=true;await assert.rejects(host.library());assert.equal(fetched,1);
 remove();await host.library();assert.equal(fetched,2);assert.deepEqual(observed,[offerA]);
 assert.throws(()=>new BrowserReadHost(fetcher).bindNativeTaskReadFence(()=>()=>{}));
});

test('native review-only connect is a trusted exact no-text intent with review receipt, never an optimistic refresh or send',async()=>{
 const {transport:t,emit,sent,trusted,edges}=harness();
 emit('ready');const epoch=t.epoch();t.beginRead()(offerA);
 emit('offered',{selection,offerId:offerA});const review=snapshot(1,false);Object.assign(review.projection,{canConnect:true,canStop:false,canClose:false});
 emit('snapshot',{requestId:null,snapshot:review});assert.equal(await t.present(epoch,selection),false);
 const intent={version:1,type:'nativeOwner.intent',revision:1,operation:'connect'};
 assert.equal(await t.action(intent),undefined);assert.equal(await trusted(()=>t.action({...intent,text:'not allowed'})),undefined);
 assert.equal(await trusted(()=>t.action(action)),undefined);
 const actual=trusted(()=>t.action(intent));assert.deepEqual(sent,[{version:1,type:'workbench.task.intent',requestId:1,payload:intent}]);
 emit('result',{requestId:1,receipt:{revision:1,outcome:'prompt_admitted'}});assert(t.pending());
 emit('result',{requestId:1,receipt:{revision:1,outcome:'requested'}});assert(t.pending());
 emit('result',{requestId:1,receipt:{revision:1,outcome:'review_opened'}});assert.deepEqual(await actual,{revision:1,outcome:'review_opened'});
 await Promise.resolve();assert.equal(edges.filter(e=>e.edge==='refresh').length,0);assert.equal(t.running(),false);assert.equal(await trusted(()=>t.action(intent)),undefined);
 emit('clear');emit('ready');assert.equal(sent.length,1);assert.notEqual(t.epoch(),epoch);t.dispose()
});
test('conceal during physical connect retires exact pending view and never retries',async()=>{
 const {transport:t,emit,sent,trusted,edges}=harness();
 emit('ready');const epoch=t.epoch();t.beginRead()(offerA);emit('offered',{selection,offerId:offerA});
 const review=snapshot(3,false);Object.assign(review.projection,{canConnect:true,canStop:false,canClose:false});emit('snapshot',{requestId:null,snapshot:review});await t.present(epoch,selection);
 const actual=trusted(()=>t.action({version:1,type:'nativeOwner.intent',revision:3,operation:'connect'}));
 emit('clear');assert.equal(await actual,undefined);emit('ready');
 emit('result',{requestId:1,receipt:{revision:3,outcome:'review_opened'}});await Promise.resolve();
 assert.equal(sent.length,1);assert.equal(edges.filter(e=>e.edge==='refresh').length,0);assert.equal(t.running(),false);t.dispose()
});

test('actual held independent disconnected chooser uses the same trusted review-only intent',async()=>{
 const {transport:t,emit,sent,trusted,edges}=harness();
 const chat={kind:'independent',chatId:'c3c3c3c3-1234-4123-9123-333333333333',catalogRevision:'3'};
 emit('ready');const epoch=t.epoch();t.beginRead()(offerA);emit('offered',{selection:chat,offerId:offerA});
 const reviewed=snapshot(1,false);reviewed.selection=chat;Object.assign(reviewed.projection,{kind:'independent',canConnect:true,canStop:false,canClose:false});
 emit('snapshot',{requestId:null,snapshot:reviewed});assert.equal(await t.present(epoch,chat),false);
 const intent={version:1,type:'nativeOwner.intent',revision:1,operation:'connect'};
 assert.equal(await t.action(intent),undefined);assert.equal(await trusted(()=>t.action({...intent,text:'draft must stay local'})),undefined);
 const r=trusted(()=>t.action(intent));assert.deepEqual(sent,[{version:1,type:'workbench.task.intent',requestId:1,payload:intent}]);
 emit('result',{requestId:1,receipt:{revision:1,outcome:'review_opened'}});assert.deepEqual(await r,{revision:1,outcome:'review_opened'});
 assert.equal(t.running(),false);assert.equal(await trusted(()=>t.action(intent)),undefined);assert.equal(edges.filter(e=>e.edge==='refresh').length,0);t.dispose()
});
