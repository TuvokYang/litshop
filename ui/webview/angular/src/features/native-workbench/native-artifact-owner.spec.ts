import {describe,it,expect} from 'vitest';
import type {ResearchSnapshot,ArtifactRef} from '../../../../src/contracts.js';
import type {NativeTaskSelection} from './native-task-owner/native-task-port.js';
import {nativeTaskSelectionFromResearch} from './native-task-owner/native-task-owner-service.js';
import {NativeArtifactOwner,preparePrivateNativeArtifacts,decodeArtifactProjection,type NativeArtifactTaskPort} from './native-artifact-owner';
const projectId='8c2c0302-e4bd-4dc4-b51d-63f31c989a41',taskId='e66595d4-64a2-4ca8-832c-974ec9716334',owner='10000000-0000-4000-8000-000000000001',choice='10000000-0000-4000-8000-000000000002';
const selection:NativeTaskSelection={kind:'task',projectId,taskId,generation:'4',taskRevision:'7',viewRevision:8};
const retained:ResearchSnapshot={projectId,taskId,revision:8,locale:'zh-CN',taskTitle:'实际任务',status:'running',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',projectGeneration:'4',taskRevision:'7',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
const artifact:ArtifactRef={projectId,receiptId:'76d64c0f-7310-4ee7-838d-a0679bd54bcb',kind:'source',documentHandle:'ticket-opaque-76d64c0f',file:{workspaceId:'workspace',generation:4,relativePath:'results/source.py',sha256:'a'.repeat(64)},actions:['open']};
const row={id:choice,artifact,beforeSha256:'b'.repeat(64)};
const projection={version:1,type:'nativeArtifact.snapshot',owner,viewRevision:1,selection,choices:[row]};
describe('exact private native task artifact owner',()=>{
 it('validates scope, bounded unique choices, previous digest and relative path',()=>{
  expect(nativeTaskSelectionFromResearch(retained)).toEqual(selection);
  expect(decodeArtifactProjection(projection)?.choices[0]?.id).toBe(choice);
  for(const wrong of [{...projection,extra:true},{...projection,choices:[{...row,id:owner}]},{...projection,choices:[{...row,beforeSha256:'short'}]},{...projection,choices:[{...row,artifact:{...artifact,file:{...artifact.file,relativePath:'../secret'}}}]},{...projection,choices:[{...row,artifact:{...artifact,file:{...artifact.file,generation:9}}}]},{...projection,choices:[{...row,artifact:{...artifact,actions:[]}}]},{...projection,choices:[row,{...row,id:owner}]},{...projection,choices:new Array(65).fill(row)}]){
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
 it('never prepares in normal HTTP or a nested document',()=>{
  const w={} as Window;Object.defineProperty(w,'top',{value:w});
  expect(preparePrivateNativeArtifacts(w,{URL:'http://127.0.0.1:4174/'} as Document)).toBeUndefined();
  expect(preparePrivateNativeArtifacts({top:w} as Window,{URL:'https://litshop.localhost/browser.html'} as Document)).toBeUndefined();
 });
});
