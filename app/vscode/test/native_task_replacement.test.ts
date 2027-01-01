import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {create,toBinary} from '@bufbuild/protobuf';
import {NativeResearchTarget,ResearchRole,ResearchTaskStatus,ResearchTodoStatus,ResearchRoleReceiptSchema,NativeTaskReplacementDraftSchema,NativeTaskReplacementRequestSchema,ReviewNativeTaskReplacementSchema,NativeTaskReplacementResultSchema,type ReviewNativeTaskReplacement,type ResearchSummary,type ResearchTaskProjection,type ResearchProgressCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {NativeResearchAgentClient,canonicalNativeResearchLaunch} from '../src/native_research_agent';
import {ApplicationClient,PreviewAvailability} from '../src/rpc';
import {NativeResearchBridge} from '../src/native_research_bridge';
import {validReplacementDraft,validateReplacementReview,validateReplacementResult,validReplacementWitness,type ReplacementWitness} from '../src/native_task_replacement_model';
import {decodeNativeResearchIntent,nativeComposerOperation,isNewTaskCommand,isReservedNewTaskCommand,type NativeResearchStatus,type NativeResearchView} from '../../../ui/webview/src/native-research-contract';
import {taskDisplayTitle} from '../../../ui/webview/src/contracts';
import {projectOwnerReplacement} from '../src/handoff_history_model';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const hash=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');
const draft=create(NativeTaskReplacementDraftSchema,{title:'继续研究',prompt:'Reproduce the experiment.',reason:'Follow up',summary:'Existing measurements'});
const witness:ReplacementWitness={taskId:id(1),revision:7n,attemptId:id(2),authoredTitle:'Original experiment',permanentTitle:'实验',status:ResearchTaskStatus.SUCCEEDED,resultUsable:true,role:create(ResearchRoleReceiptSchema,{projectId:id(3),projectGeneration:1n,bindingId:id(4),bindingRevision:1n,role:ResearchRole.EXECUTOR,name:'Executor'}),profileName:'Reviewed Agent',dependencies:[id(5)]};
const request=create(NativeTaskReplacementRequestSchema,{scope:{ownerSession:id(6),projectId:id(3),projectGeneration:1n,target:NativeResearchTarget.MANUAL,taskId:id(1),taskRevision:7n},viewId:id(7),expectedRevision:10n,draft});
const sign=(r:ReviewNativeTaskReplacement)=>{r.reviewSha256='';r.reviewSha256=hash(toBinary(ReviewNativeTaskReplacementSchema,r));return r};
const review=()=>sign(create(ReviewNativeTaskReplacementSchema,{reviewId:id(8),requestSha256:hash(toBinary(NativeTaskReplacementRequestSchema,request)),request:structuredClone(request),preview:{projectId:id(3),projectGeneration:1n,scheduleRevision:10n,graphRevision:0n,oldTask:{taskId:id(1),revision:7n,authoredTitle:witness.authoredTitle,permanentTitle:witness.permanentTitle,status:witness.status,resultUsable:true},oldAttemptId:id(2),newTaskId:id(9),newTitle:draft.title,newPrompt:draft.prompt,reason:draft.reason,summary:draft.summary,role:structuredClone(witness.role),profileName:witness.profileName,dependencies:[{taskId:id(5),revision:6n,authoredTitle:'Dependency',status:ResearchTaskStatus.SUCCEEDED,resultUsable:true}],remainingTodos:[{todoId:id(10),revision:8n,title:'Verify',status:ResearchTodoStatus.PENDING}],handoffId:id(11)}}));
test('replacement review exact native selected terminal witness and request; rehashed alterations rejected',()=>{
 assert(validReplacementWitness(witness));assert(validReplacementDraft(draft));const r=review();validateReplacementReview(request,witness,r);
 for(const mutate of [(r:ReviewNativeTaskReplacement)=>{r.preview!.oldAttemptId=id(12)},(r:ReviewNativeTaskReplacement)=>{r.preview!.oldTask!.status=ResearchTaskStatus.FAILED},(r:ReviewNativeTaskReplacement)=>{r.preview!.oldTask!.permanentTitle='不同'},(r:ReviewNativeTaskReplacement)=>{r.preview!.dependencies[0].taskId=id(12)},(r:ReviewNativeTaskReplacement)=>{r.preview!.role!.bindingId=id(12)},(r:ReviewNativeTaskReplacement)=>{r.preview!.profileName='Other Agent'},(r:ReviewNativeTaskReplacement)=>{r.preview!.newPrompt='Unexpected'},(r:ReviewNativeTaskReplacement)=>{r.preview!.remainingTodos[0].status=ResearchTodoStatus.DONE}]){
  const forged=review();mutate(forged);assert.throws(()=>validateReplacementReview(request,witness,sign(forged)));
 }
 const result=create(NativeTaskReplacementResultSchema,{applied:true,reviewSha256:r.reviewSha256,projectId:id(3),projectGeneration:1n,oldTaskId:id(1),oldRevision:7n,oldStatus:witness.status,oldAttemptId:id(2),newTaskId:id(9),newRevision:11n,handoffId:id(11),sequence:11n,createdMs:100n});
 validateReplacementResult(r,result);
 assert.throws(()=>validateReplacementResult(r,{...result,handoffId:id(12)}));assert.throws(()=>validateReplacementResult(r,{...result,newRevision:12n}));assert.throws(()=>validateReplacementResult(r,{...result,reviewSha256:'f'.repeat(64)}));
 assert(!validReplacementDraft({...draft,title:'a'.repeat(17)}));assert(!validReplacementDraft({...draft,prompt:'\0'}));assert(!validReplacementDraft({...draft,summary:'a'.repeat(129)}));assert(!validReplacementDraft(create(NativeTaskReplacementDraftSchema,{title:draft.title,prompt:draft.prompt,reason:draft.reason,summary:draft.summary,artifacts:[{relativePath:'../outside',sha256:'a'.repeat(64)}]})));
});
const status:NativeResearchStatus={kind:'manual',title:'Old',role:'executor',canReplaceTask:true,state:{phase:'closed',canStart:true,canSend:false,canStop:false,canClose:false,canReclaim:false,workerReaped:true,archiveFailed:false},messages:[{human:false,text:'Original answer',complete:true}],hasMore:false};
test('reserved slash command is not sent to ACP; consumed and uncertain views stay inert',async()=>{
 assert.equal(nativeComposerOperation('/newtask',{...status,busy:false}),'newtask');
 assert.equal(nativeComposerOperation('/newtask',{...status,busy:false,canReplaceTask:false,state:{...status.state,canSend:true}}),undefined);
 assert.equal(decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:1,operation:'send',text:' /newtask '}),undefined);
 const ready={...status,busy:false,canReplaceTask:false,state:{...status.state,workerReaped:false,canSend:true}};
 for(const text of ['/newtask extra','  /newtask\tfoo','/newtask\nfoo','\u0085/newtask\u2003arg']){
  assert(isReservedNewTaskCommand(text));assert(!isNewTaskCommand(text));
  assert.equal(nativeComposerOperation(text,{...status,busy:false}),undefined);assert.equal(nativeComposerOperation(text,ready),undefined);
  assert.equal(decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:1,operation:'send',text}),undefined);
 }
 assert(isNewTaskCommand('\u0085/newtask\u2003'));
 assert.equal(nativeComposerOperation('explain /newtask',ready),'send');assert.equal(nativeComposerOperation('/newtasks',ready),'send');

 for(const outcome of ['applied','uncertain'] as const){
  let reads=0,called=0;const views:NativeResearchView[]=[];
  const bridge=new NativeResearchBridge({isClosed:false,status:async()=>{reads++;return structuredClone(status)},choices:async()=>[],control:async()=>{throw Error('No launch or ACP send')}},'en-US',async()=>undefined,async()=>undefined,v=>views.push(v),()=>{},undefined,undefined,async()=>{called++;return outcome});
  try{
   await bridge.receive({version:1,type:'nativeResearch.ready'});const current=()=>views.at(-1)!;const revision=current().revision;
   const intent={version:1,type:'nativeResearch.intent',revision,operation:'newtask'};
   await bridge.receive({...intent,approved:true});await bridge.receive({...intent,text:'fake approval'});await bridge.receive({...intent,revision:revision+1});assert.equal(called,0);
   await bridge.receive(intent);assert.equal(called,1);assert.equal(reads,1);assert.equal(current().replacementOutcome,outcome);assert(!current().state.canStart&&!current().canReplaceTask);assert.deepEqual(current().messages,status.messages);assert.equal(current().clearDraft,outcome==='applied'?'/newtask':undefined);
   await bridge.receive({...intent,revision:current().revision});await bridge.receive({...intent,operation:'refresh',revision:current().revision});assert.equal(called,1);assert.equal(reads,1);
  }finally{bridge.dispose()}
 }
});
// Opt-in actual native daemon; initialized and verified by Rust fixture.
const prefix='LITSHOP_TEST_NATIVE_REPLACEMENT_';
const enabled=Object.keys(process.env).some(k=>k.startsWith(prefix));
test('actual native task replacement declines first then archives old attempt and creates unopened Pending task',{skip:!enabled,timeout:90000},async()=>{
 const env=(k:string)=>{const v=process.env[prefix+k];assert(v,'missing exact fixture field '+k);return v};
 const executable=env('DAEMON'),library=env('LIBRARY'),researchBase=env('BASE'),projectRoot=env('ROOT'),configRoot=env('CONFIG'),project={id:env('PROJECT'),generation:BigInt(env('GENERATION'))},taskId=env('TASK');
 let read:ApplicationClient|undefined,c:NativeResearchAgentClient|undefined;
 try{
  read=await ApplicationClient.connect({executable,library,researchBase,progressArchiveBase:configRoot},{preview:()=>PreviewAvailability.UNSUPPORTED});assert(!read.capabilities.nativeTaskReplacement);
  async function tasks(){const p=(await read!.studies()).projects.find((p:ResearchSummary)=>p.id===project.id&&p.generation===project.generation);assert(p);const h=await read!.openResearchProgress(p),rows:ResearchTaskProjection[]=[];try{let cursor:ResearchProgressCursor|undefined;do{const page=await read!.readResearchProgress(h,{case:'tasks',value:{}},cursor);assert.equal(page.rows.case,'tasks');if(page.rows.case==='tasks')rows.push(...page.rows.value.rows);cursor=page.next}while(cursor);return rows}finally{await read!.releaseResearchProgress(h)}}
  const old=(await tasks()).find(r=>r.id===taskId);assert(old?.actualAttemptAgent?.role&&old.times?.lastRun);
  const role=old.actualAttemptAgent.role;
  const selectedRole=({[ResearchRole.EXECUTOR]:'executor',[ResearchRole.VERIFIER]:'verifier',[ResearchRole.REVIEWER]:'reviewer',[ResearchRole.WRITER]:'writer',[ResearchRole.RESEARCHER]:'researcher'} as const)[role.role as 2|3|4|5|7];assert(selectedRole);
  const w:ReplacementWitness={taskId,revision:old.revision,attemptId:old.times.lastRun,authoredTitle:old.title,permanentTitle:old.permanentTitle,status:old.status,resultUsable:old.resultUsable,role,profileName:old.actualAttemptAgent.profileName,dependencies:[...old.dependencies],parentId:old.parentId};
  assert(validReplacementWitness(w));
  let allow=false,reviews=0;const launch=await canonicalNativeResearchLaunch({executable,library,researchBase},projectRoot,configRoot);
  c=await NativeResearchAgentClient.connect(launch,researchBase,project,{confirmLaunch:async()=>{throw Error('Replacement must not launch')},chooseWorkflow:async()=>undefined,readMainHistory:async()=>({messages:[]}),confirmReplacement:async r=>{reviews++;assert.equal(r.preview?.oldAttemptId,w.attemptId);assert.equal(r.preview?.newTitle,draft.title);return allow}});
  c.select({kind:'manual',title:taskDisplayTitle(old.title,old.permanentTitle),role:selectedRole,taskId,taskRevision:old.revision,replacementWitness:w});
  assert((await c.status()).canReplaceTask);await assert.rejects(c.replaceTask(draft));assert.equal(reviews,1);
  assert((await c.status()).canReplaceTask);allow=true;const result=await c.replaceTask(draft);assert(result.applied);assert.equal(reviews,2);
  await c.dispose();c=undefined;
  const rows=await tasks(),archived=rows.find(r=>r.id===taskId),fresh=rows.find(r=>r.id===result.newTaskId);
  assert(archived&&fresh);assert.equal(archived.status,ResearchTaskStatus.INVALIDATED);assert.equal(archived.revision,result.sequence);assert.equal(archived.times?.lastRun,w.attemptId);assert.equal(archived.title,w.authoredTitle);assert.equal(fresh.status,ResearchTaskStatus.PENDING);assert.equal(fresh.title,draft.title);assert.equal(fresh.revision,result.newRevision);assert(!fresh.activeRun&&!fresh.times?.lastRun);assert.equal(fresh.assignedRole?.bindingId,role.bindingId);
  // The same canonical archived context event is exposed on each side,
  // including provenance in the typed detail. It is NOT graph or old-agent output.
  const p=(await read.studies()).projects.find(p=>p.id===project.id&&p.generation===project.generation);assert(p);const h=await read.openResearchProgress(p);
  try{
   const out=(await read.readHandoffHistory(h,taskId,0n,1,result.handoffId)).rows[0];
   const incoming=(await read.readHandoffHistory(h,result.newTaskId,0n,1,result.handoffId)).rows[0];
   assert(out&&incoming);assert.equal(out.eventId,incoming.eventId);assert.equal(out.eventId,result.handoffId);assert.equal(out.sequence,result.sequence);assert.equal(out.ownerReplacement?.ownerReviewed,true);assert.equal(out.ownerReplacement?.archivedSourceStatus,w.status);assert.deepEqual(projectOwnerReplacement(out),projectOwnerReplacement(incoming));assert(!out.route&&!incoming.route);assert.equal(out.summary,draft.summary);assert.equal(incoming.summary,draft.summary);
  }finally{await read.releaseResearchProgress(h)}

 }finally{await c?.dispose();await read?.dispose()}
});
