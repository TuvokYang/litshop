import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserWorkbench} from '../dist/browser.js';

// Exercise the actual canonical Workbench prototype against controlled
// retained view/epoch fixtures. No native selection permit, provider,
// navigation, file open or physical Windows claim.
const id='321e1794-9eeb-4f19-b41a-1aa1ac00c498',readerId='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const makeDialog=()=>({open:true,close(){this.open=false},remove(){this.removed=true}});
function shell(mode){
 const log=[];let taskEpoch=7,readerEpoch=9,pending=false;
 const w=Object.create(BrowserWorkbench.prototype);
 Object.assign(w,{mode,disposed:false,busy:false,settingsSurfaceWitness:{},resultRoot:false,libraryPageDepth:2,
   nativeTask:{epoch:()=>taskEpoch,pending:()=>pending},
   nativeReader:{epoch:()=>readerEpoch},
   refreshNativeTask(){log.push('task-read')},refreshNativeReader(){log.push('reader-read')}});
 if(mode==='research'){w.chatHistory={summary:{id,revision:'3'}};w.chatView={};}
 else{
  const row={id:readerId,revision:'5',title:'Retained paper'};
  w.libraryView={};w.librarySnapshot={selectedItemId:row.id,detail:{summary:row},items:[row],nativeReader:{}};
 }
 return {w,log,setTaskEpoch:n=>{taskEpoch=n},setReaderEpoch:n=>{readerEpoch=n},pending:v=>{pending=v}};
}
function localDocument(fn){
 const before=globalThis.document;globalThis.document={hidden:false};
 return Promise.resolve().then(fn).finally(()=>{if(before===undefined)delete globalThis.document;else globalThis.document=before;});
}
function modal(w,read){
 const dialog=makeDialog();let disposed=0;
 w.settingsDialog=dialog;w.nativeSettings={dialog,owner:new AbortController(),dispose(){disposed++},ready:read.ready,restore:read.restore,editorRequested:false};
 return {dialog,get disposed(){return disposed}};
}
test('ordinary settings close restores only exact same read-withdrawn task, after local read settles',()=>localDocument(async()=>{
 const f=shell('research'),w=f.w,restore=w.captureSettingsReadRestore();
 assert.equal(restore.task.selection.kind,'independent');assert(!restore.started);
 let finish;const m=modal(w,{restore,ready:new Promise(resolve=>{finish=resolve})});
 restore.started=true; // actual successful read fence; no selection permit
 w.closeSettingsPresentation(m.dialog,true);
 assert.equal(m.disposed,1);assert(m.dialog.removed&&!m.dialog.open);assert.deepEqual(f.log,[]);
 finish(true);await Promise.resolve();assert.deepEqual(f.log,['task-read']);assert.equal(w.taskRefreshPending,true);
 // A duplicate close cannot repeat the owner's one ordinary read restore.
 w.closeSettingsPresentation(m.dialog,true);await Promise.resolve();assert.deepEqual(f.log,['task-read']);
}));
test('native editor/physical retirement, stale actor, pending job or failed read fence cannot restore a task',()=>localDocument(async()=>{
 for(const scenario of ['editor','surface','epoch','actor','view','pending','not-started','new-modal']){
  const f=shell('research'),w=f.w,restore=w.captureSettingsReadRestore();restore.started=scenario!=='not-started';
  let finish;const m=modal(w,{restore,ready:new Promise(resolve=>{finish=resolve})});
  w.closeSettingsPresentation(m.dialog,scenario!=='editor');
  if(scenario==='surface')w.settingsSurfaceWitness={};
  if(scenario==='epoch')f.setTaskEpoch(8);
  if(scenario==='actor')w.chatHistory={summary:{id:readerId,revision:'3'}};
  if(scenario==='view')w.chatView={};
  if(scenario==='pending')f.pending(true);
  if(scenario==='new-modal')w.settingsDialog=makeDialog();
  finish(false);await Promise.resolve();
  assert.deepEqual(f.log,[],scenario);
 }
}));
test('ordinary close requests exact prior reader row read, never an outdated alias or changed page',()=>localDocument(async()=>{
 for(const scenario of ['same','changed-revision','changed-page','changed-epoch','different-view','pending']){
  const f=shell('library'),w=f.w,restore=w.captureSettingsReadRestore();restore.started=true;
  // The settings read fence immediately removes old attachment choices.
  delete w.librarySnapshot.nativeReader;
  let finish;const m=modal(w,{restore,ready:new Promise(resolve=>{finish=resolve})});w.closeSettingsPresentation(m.dialog,true);
  if(scenario==='changed-revision')w.librarySnapshot.detail.summary={...w.librarySnapshot.detail.summary,revision:'6'};
  if(scenario==='changed-page')w.libraryPageDepth=3;
  if(scenario==='changed-epoch')f.setReaderEpoch(10);
  if(scenario==='different-view')w.libraryView={};
  if(scenario==='pending')f.pending(true);
  finish(true);await Promise.resolve();
  assert.deepEqual(f.log,scenario==='same'?['reader-read']:[],scenario);
  if(scenario==='same')assert.equal(w.readerRefreshEpoch,9);
  assert.equal(w.librarySnapshot.nativeReader,undefined);
 }
}));
