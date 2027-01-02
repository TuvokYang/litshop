import {describe,it,expect} from 'vitest';
import {decodeOwnerArtifactDocument} from '../../../../src/artifact-document.js';
import {decodeOwnerDiff,type Offer} from '../artifact-diff/artifact-diff-model.js';
import type {ResearchSnapshot,ArtifactRef} from '../../../../src/contracts.js';
import type {NativeTaskSelection} from './native-task-owner/native-task-port.js';
import {nativeTaskSelectionFromResearch} from './native-task-owner/native-task-owner-service.js';
import {NativeArtifactOwner,preparePrivateNativeArtifacts,decodeArtifactProjection,type NativeArtifactTaskPort} from './native-artifact-owner';
const projectId='8c2c0302-e4bd-4dc4-b51d-63f31c989a41',taskId='e66595d4-64a2-4ca8-832c-974ec9716334',owner='10000000-0000-4000-8000-000000000001',lineage='10000000-0000-4000-8000-000000000004',choice='10000000-0000-4000-8000-000000000002';
const selection:NativeTaskSelection={kind:'task',projectId,taskId,generation:'4',taskRevision:'7',viewRevision:8};
const retained:ResearchSnapshot={projectId,taskId,revision:8,locale:'zh-CN',taskTitle:'实际任务',status:'running',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',projectGeneration:'4',taskRevision:'7',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
const artifact:ArtifactRef={projectId,receiptId:'76d64c0f-7310-4ee7-838d-a0679bd54bcb',kind:'source',documentHandle:'ticket-opaque-76d64c0f',file:{workspaceId:'workspace',generation:4,relativePath:'results/source.py',sha256:'a'.repeat(64)},actions:['open']};
const row={id:choice,artifact,beforeSha256:'b'.repeat(64)};
const projection={version:1,type:'nativeArtifact.snapshot',owner,lineage,viewRevision:1,selection,choices:[row]};
describe('exact private native task artifact owner',()=>{
 it('validates scope, bounded unique choices, previous digest and relative path',()=>{
  expect(nativeTaskSelectionFromResearch(retained)).toEqual(selection);
  expect(decodeArtifactProjection(projection)?.choices[0]?.id).toBe(choice);
  for(const wrong of [{...projection,extra:true},{...projection,lineage:owner},{...projection,lineage:choice},{...projection,lineage:'raw attempt'},{...projection,choices:[{...row,id:owner}]},{...projection,choices:[{...row,beforeSha256:'short'}]},{...projection,choices:[{...row,artifact:{...artifact,file:{...artifact.file,relativePath:'../secret'}}}]},{...projection,choices:[{...row,artifact:{...artifact,file:{...artifact.file,generation:9}}}]},{...projection,choices:[{...row,artifact:{...artifact,actions:[]}}]},{...projection,choices:[row,{...row,id:owner}]},{...projection,choices:new Array(65).fill(row)}]){
   expect(decodeArtifactProjection(wrong)).toBeUndefined();
  }
 });
 it('keeps only exact current read, denies programmatic click and unrelated results, retires replay',()=>{
  const posted:unknown[]=[];let current:NativeTaskSelection|undefined=selection;
  let fence:Parameters<NativeArtifactTaskPort['bindArtifactFence']>[0]|undefined;
  const service=new NativeArtifactOwner({postMessage:m=>posted.push(m),addEventListener(){},removeEventListener(){}},{currentArtifactSelection:()=>current,bindArtifactFence:f=>{fence=f;return()=>{fence=undefined;}}});
  const mount={};service.bind(mount,retained);service.receive(projection);
  expect(service.available()).toBe(true);expect(service.choiceViews()[0]?.name).toBe('source.py');expect(service.choiceViews()[0]?.canDiff).toBe(true);
  expect(service.request(service.choices()[0]!,'diff',new Event('click'))).toBe(false);expect(posted).toEqual([]);
  service.receive({version:1,type:'workbench.artifact.result',requestId:1,owner,viewRevision:1,choice,operation:'diff',outcome:'diff',payload:{beforeText:'untested',afterText:'untested'}});
  expect(service.delivery()).toBeNull();
  fence!.retire();expect(service.available()).toBe(false);service.receive(projection);expect(service.available()).toBe(false);
  current={...selection,taskRevision:'8'};service.receive({...projection,viewRevision:2});expect(service.available()).toBe(false);
  current=selection;service.receive({...projection,viewRevision:3});expect(service.available()).toBe(true);service.dispose();
  expect(fence).toBeUndefined();service.receive({...projection,viewRevision:4});expect(service.available()).toBe(false);expect(service.delivery()).toBeNull();
 });
 it('reconfirms only a mounted verified immutable display under the exact opaque lineage',async()=>{
  const source='actual captured bytes';const bytes=new TextEncoder().encode(source);
  const hash=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes as BufferSource)),b=>b.toString(16).padStart(2,'0')).join('');
  const posted:unknown[]=[];let current:NativeTaskSelection|undefined=selection;
  let fence:Parameters<NativeArtifactTaskPort['bindArtifactFence']>[0]|undefined;
  const service=new NativeArtifactOwner({postMessage:m=>posted.push(m),addEventListener(){},removeEventListener(){}},{currentArtifactSelection:()=>current,bindArtifactFence:f=>{fence=f;return()=>{fence=undefined;}}});
  const mount={};const actual={...artifact,file:{...artifact.file,sha256:hash}};const p={...projection,choices:[{id:choice,artifact:actual}]};
  service.bind(mount,retained);service.receive(p);
  const context=service.artifactSnapshot()!;const raw={projectId,taskId,viewRevision:1,artifact:actual,sourceText:source};
  expect(await decodeOwnerArtifactDocument(context,raw)).toBeDefined();
  // This is an immutable-display reducer test after the real SHA decoder,
  // not a synthetic trusted click or a physical admission claim.
  const d={id:1,lineage,context,kind:'document' as const,raw};
  service['acceptVerifiedDelivery'](d);service.confirmDelivery(d);expect(service.displayVisible()).toBe(true);
  fence!.suspendForRead();expect(service.available()).toBe(false);expect(service.delivery()).toBe(d);expect(service.displayVisible()).toBe(false);
  // Current actual actor is absent during a real read. A stamped historical
  // notice cannot expose the quarantined bytes without current proof.
  current=undefined;service.bind(mount,retained);
  service.receive({version:1,type:'workbench.artifact.withdraw',owner,lineage,viewRevision:1,mode:'historical'});
  expect(service.displayVisible()).toBe(false);expect(service.delivery()).toBe(d);
  current={...selection,viewRevision:9};const newer={...retained,revision:9};service.bind(mount,newer);
  const newOwner='10000000-0000-4000-8000-000000000005',newChoice='10000000-0000-4000-8000-000000000006';
  const p2={...p,owner:newOwner,viewRevision:2,selection:current,choices:[{id:newChoice,artifact:{...actual,documentHandle:'new-owner-opaque-handle',file:{...actual.file,workspaceId:'new-owner-workspace'}}}]};
  service.receive(p2);expect(service.delivery()).toBe(d);expect(service.displayVisible()).toBe(true);expect(service.historical()).toBe(true);
  expect(service.artifactSnapshot()).not.toBe(context);expect(service.choices()[0]?.id).toBe(newChoice);expect(service.choices()).not.toContain(p.choices[0]);expect(posted).toEqual([]);
  // Stale stamped clear/withdraw must not affect the new live action view.
  service.receive({version:1,type:'workbench.artifact.clear',owner,lineage,viewRevision:1});
  service.receive({version:1,type:'workbench.artifact.withdraw',owner,lineage,viewRevision:1,mode:'refresh'});
  expect(service.available()).toBe(true);expect(service.delivery()).toBe(d);expect(service.displayVisible()).toBe(true);
  const ctx2=service.artifactSnapshot()!;const raw2={...raw,viewRevision:2,artifact:p2.choices[0]!.artifact};
  expect(await decodeOwnerArtifactDocument(ctx2,raw2)).toBeDefined();
  const d2={id:2,lineage,context:ctx2,kind:'document' as const,raw:raw2};
  service['acceptVerifiedDelivery'](d2);service.confirmDelivery(d2);service.closeDisplay(d);expect(service.delivery()).toBe(d2);
  // A new actual attempt may have the same public actor coordinates.
  // Only the host's distinct opaque lineage clears the old display.
  service.receive({...p2,owner:'10000000-0000-4000-8000-000000000007',lineage:'10000000-0000-4000-8000-000000000008',viewRevision:3});
  expect(service.delivery()).toBeNull();expect(service.available()).toBe(true);
  fence!.retire();expect(service.available()).toBe(false);expect(service.delivery()).toBeNull();service.dispose();
 });
 it('hard clear after a soft fence removes the exact old mounted view even without live aliases',async()=>{
  const source='confirmed old file';
  const hash=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(source) as BufferSource)),b=>b.toString(16).padStart(2,'0')).join('');
  const posted:unknown[]=[];let fence:Parameters<NativeArtifactTaskPort['bindArtifactFence']>[0]|undefined;
  const service=new NativeArtifactOwner({postMessage:m=>posted.push(m),addEventListener(){},removeEventListener(){}},{currentArtifactSelection:()=>selection,bindArtifactFence:f=>{fence=f;return()=>{fence=undefined;}}});
  const actual={...artifact,file:{...artifact.file,sha256:hash}};const p={...projection,choices:[{id:choice,artifact:actual}]};
  service.bind({},retained);service.receive(p);
  const context=service.artifactSnapshot()!;const raw={projectId,taskId,viewRevision:1,artifact:actual,sourceText:source};
  expect(await decodeOwnerArtifactDocument(context,raw)).toBeDefined();
  const d={id:1,lineage,context,kind:'document' as const,raw};
  service['acceptVerifiedDelivery'](d);service.confirmDelivery(d);
  fence!.suspendForRead();expect(service.available()).toBe(false);expect(service.delivery()).toBe(d);
  service.receive({version:1,type:'workbench.artifact.clear',owner,lineage,viewRevision:1});
  expect(service.delivery()).toBeNull();expect(service.displayVisible()).toBe(false);
  service.receive(p);expect(service.available()).toBe(false);expect(service.delivery()).toBeNull();expect(posted).toEqual([]);service.dispose();
 });
 it('stale exact diff close cannot remove a later verified diff on the same lineage',async()=>{
  const before='before\n',after='after\n';
  const digest=async(s:string)=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(s) as BufferSource)),b=>b.toString(16).padStart(2,'0')).join('');
  const actual={...artifact,file:{...artifact.file,sha256:await digest(after)}},beforeSha256=await digest(before);
  const service=new NativeArtifactOwner({postMessage(){},addEventListener(){},removeEventListener(){}},{currentArtifactSelection:()=>selection,bindArtifactFence:()=>()=>{}});
  service.bind({},retained);service.receive({...projection,choices:[{id:choice,artifact:actual,beforeSha256}]});
  const context=service.artifactSnapshot()!;
  const offer:Offer={id:choice,projectId,taskId,viewRevision:1,artifact:actual,beforeSha256};
  const raw={offerId:choice,beforeText:before,afterText:after};
  expect(await decodeOwnerDiff(context,offer,raw)).toBeDefined();
  const d={id:1,lineage,context,kind:'diff' as const,offer,raw};
  service['acceptVerifiedDelivery'](d);service.confirmDelivery(d);
  const id='10000000-0000-4000-8000-000000000009',newOwner='10000000-0000-4000-8000-000000000010';
  service.receive({...projection,owner:newOwner,viewRevision:2,choices:[{id,artifact:actual,beforeSha256}]});
  expect(service.delivery()).toBe(d);
  const context2=service.artifactSnapshot()!;const offer2={...offer,id,viewRevision:2},raw2={...raw,offerId:id};
  expect(await decodeOwnerDiff(context2,offer2,raw2)).toBeDefined();
  const d2={id:2,lineage,context:context2,kind:'diff' as const,offer:offer2,raw:raw2};
  service['acceptVerifiedDelivery'](d2);service.confirmDelivery(d2);
  service.closeDiff(d);expect(service.delivery()).toBe(d2);service.closeDiff(d2);expect(service.delivery()).toBeNull();service.dispose();
 });
 it('never prepares in normal HTTP or a nested document',()=>{
  const w={} as Window;Object.defineProperty(w,'top',{value:w});
  expect(preparePrivateNativeArtifacts(w,{URL:'http://127.0.0.1:4174/'} as Document)).toBeUndefined();
  expect(preparePrivateNativeArtifacts({top:w} as Window,{URL:'https://litshop.localhost/browser.html'} as Document)).toBeUndefined();
 });
});
