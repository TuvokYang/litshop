import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserReadHost,previewErrorCategory} from '../dist/browser-host.js';

const id='321e1794-9eeb-4f19-b41a-1aa1ac00c498',project={id,name:'Actual project',generation:'3'};
const snapshot={projectId:id,taskId:id,revision:8,taskTitle:project.name,status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:project.name,taskCounts:{done:0,total:0},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:false,tasks:[]}};
const reply=JSON.stringify({version:1,type:'research.snapshot',snapshot});
const offer='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const headers={'Content-Type':'application/json','X-Litshop-Task-Offer':offer};
const bytes=text=>new TextEncoder().encode(text);
const rejected=(promise,category)=>assert.rejects(promise,error=>previewErrorCategory(error)===category&&error.message===category);

test('aborted read cannot establish a native offer or return a completed old projection',async()=>{
 let calls=0,finish;const old=new AbortController(),captures=[];
 const transport=async()=>{calls++;if(calls===1)return new Response(new ReadableStream({start(controller){controller.enqueue(bytes(reply));finish=()=>controller.close()}}),{headers});return new Response(reply,{headers});};
 const host=BrowserReadHost.nativeRead(transport);
 host.bindNativeTaskReadFence(()=>value=>captures.push(value));
 const pending=host.selectProject(project,old.signal);
 const settlement=rejected(pending,'http-stale');
 await Promise.resolve();
 old.abort();finish();await settlement;
 assert.deepEqual(captures,[]);
 await rejected(host.selectProject(project,old.signal),'http-stale');
 assert.equal(calls,1);
 assert.equal((await host.selectProject(project)).projectId,id);assert.deepEqual(captures,[offer]);
});
test('bounded stream malformed UTF-8/json and raw body errors stay opaque, with no task-offer callback',async()=>{
 let cancelled=0;
 const tooLarge=()=>new Response(new ReadableStream({start(c){c.enqueue(new Uint8Array(1024*1024));c.enqueue(Uint8Array.of(1));},cancel(){cancelled++;throw Error('private cancel reason')}}),{headers});
 const samples=[
  [()=>new Response('not-json-private',{headers}),'invalid-json'],
  [()=>new Response(Uint8Array.of(0xff),{headers}),'invalid-json'],
  [()=>new Response(new ReadableStream({start(c){c.error(Error('private path or credential'))}}),{headers}),'transport'],
  [tooLarge,'too-large'],
  [()=>new Response('private error body',{status:409,headers}),'http-stale'],
  [()=>new Response('private error body',{status:503,headers}),'http-unavailable'],
 ];
 for(const [response,category] of samples){
  const host=BrowserReadHost.nativeRead(async()=>response()),captures=[];
  host.bindNativeTaskReadFence(()=>value=>captures.push(value));
  await rejected(host.selectProject(project),category);assert.deepEqual(captures,[]);
 }
 assert.equal(cancelled,1);
});
