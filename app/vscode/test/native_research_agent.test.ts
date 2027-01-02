import test from 'node:test';import assert from 'node:assert/strict';import path from 'node:path';import os from 'node:os';import {mkdtemp,mkdir,writeFile,readFile,lstat,rm} from 'node:fs/promises';import {randomUUID} from 'node:crypto';import {create} from '@bufbuild/protobuf';
import {NativeResearchAgentClient,canonicalNativeResearchLaunch,type NativeResearchSelection} from '../src/native_research_agent';
import {captureNativeOriginalEditor,deriveOriginalUtf8Selection} from '../src/native_resident_selection';
import {pathToFileURL} from 'node:url';
import {residentActorScope,residentReservationState} from '../src/native_resident_model';
import {NativeResearchBridge,type NativeResearchPort} from '../src/native_research_bridge';
import {NativeResearchWorkflowSchema,ResearchRole,NativeGraphProposalState,NativeResidentPhase,NativeResidentDoiProvider,NativeResidentClaimState,NativeResidentClaimGrade,NativeResidentOriginalKind,ResearchEvidenceSelection} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeResearchStatus,NativeResearchView} from '../../../ui/webview/src/native-research-contract';
async function fixture(mode='normal'){
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-native-research-')),library=path.join(dir,'library'),researchBase=path.join(dir,'research'),projectRoot=path.join(researchBase,'exact-study'),configRoot=path.join(dir,'litshop'),executable=path.join(dir,'litshopd');
 await mkdir(library);await mkdir(projectRoot,{recursive:true});await mkdir(configRoot);await writeFile(path.join(configRoot,'fixture-mode'),mode);await writeFile(executable,'#!'+process.execPath+'\nrequire('+JSON.stringify(path.join(__dirname,'native_research_peer.js'))+')\n',{mode:0o700});
 return {dir,configRoot,researchBase,launch:await canonicalNativeResearchLaunch({executable,library,researchBase},projectRoot,configRoot),project:{id:randomUUID(),generation:1n}};
}
const main:NativeResearchSelection={kind:'coordinator',title:'Research',role:'coordinator'};
const historical:NativeResearchSelection={kind:'manual',title:'Experiment',role:'verifier',taskId:randomUUID(),taskRevision:7n};
test('native owner lane: exact review, main admission pending archive, manual task history and reclaim without second daemon', {skip:process.platform==='win32'},async()=>{
 const f=await fixture();let c:NativeResearchAgentClient|undefined,b:NativeResearchBridge<any>|undefined;
 try{
  let approved=false,launches=0;
  c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async r=>{launches++;assert.equal(r.launch!.profileName,'Reviewed Agent');assert.equal(r.launch!.executableSha256,'a'.repeat(64));assert.deepEqual(r.launch!.environmentRefs,['SERVICE_KEY']);assert.equal(r.launch!.osContained,false);return approved},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{metadata:true,delegate:true}),readMainHistory:async()=>({messages:[],historyIssue:'unavailable'})});
  c.select(main);const views:NativeResearchView[]=[],warnings:string[]=[];
  const attach=()=>{b?.dispose();views.length=0;b=new NativeResearchBridge(c!,'zh-CN',async p=>p[0],async()=> '需要补充复现',v=>views.push(v),w=>warnings.push(w));};const latest=()=>views.at(-1)!;
  const click=async(op:string,text?:string,revision=latest().revision)=>b!.receive({version:1,type:'nativeResearch.intent',revision,operation:op,...(text!==undefined?{text}:{})});
  attach();await b!.receive({version:1,type:'nativeResearch.ready'});assert(latest().state.canStart);
  await b!.receive({version:1,type:'nativeResearch.intent',revision:latest().revision,operation:'start',approved:true});assert.equal(launches,0);
  await click('start');assert.equal(launches,1);assert(latest().state.canStart);approved=true;await click('start');assert.equal(launches,2);assert(latest().state.canSend);
  const stale=latest().revision;await click('send','Main conversation');assert(latest().state.canStop);assert.equal(latest().clearDraft,'Main conversation');assert(!c.isClosed);assert(!warnings.includes('archive-failed'));
  await click('send','stale replay',stale);await click('stop');assert(latest().state.canSend);
  b!.dispose();c.select(historical);attach();await b!.receive({version:1,type:'nativeResearch.ready'});await click('start');assert.equal(launches,3);assert(latest().state.canSend);assert(latest().state.canReclaim);
  await click('send','Manual follow-up');assert.equal(latest().messages[0]?.text,'Manual follow-up');await click('stop');assert.equal(latest().messages[1]?.text,'Saved follow-up answer');
  await click('reclaim');assert.equal(latest().state.reclaim,'consumed');assert(!latest().state.canReclaim);await click('close');assert(latest().state.workerReaped);
  const publicView=JSON.stringify(latest());assert(!publicView.includes('selectionId')&&!publicView.includes('sessionEpoch')&&!publicView.includes('SERVICE_KEY')&&!publicView.includes(f.configRoot)&&!publicView.includes(historical.taskId));
  b!.dispose();c.select(main);attach();await b!.receive({version:1,type:'nativeResearch.ready'});assert(latest().state.canSend);await click('close');assert(latest().state.workerReaped);
  assert.equal(await readFile(path.join(f.configRoot,'receipts'),'utf8'),'1:1:false\n1:1:true\n1:2:true\n1:3:true\n2:1:true\n2:2:true\n2:3:true\n2:5:true\n2:4:true\n1:4:true\n');
 }finally{b?.dispose();await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('native owner lane rejects forged cross-project reverse review before any native prompt',{skip:process.platform==='win32'},async()=>{
 const f=await fixture('forged');let c:NativeResearchAgentClient|undefined;
 try{let launched=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async()=>{launched++;return true},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const choices=await c.choices();await c.status();await assert.rejects(c.control('start',undefined,{...choices[0]}));await assert.rejects(c.control('start',undefined,choices[0]));assert.equal(launched,0);assert(c.isClosed);await assert.rejects(readFile(path.join(f.configRoot,'receipts')))}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

test('classified actual connection failure is a bounded status, not an admitted prompt or automatic restart',{skip:process.platform==='win32'},async()=>{const f=await fixture('failed');let c:NativeResearchAgentClient|undefined;try{c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const choices=await c.choices();await c.status();await c.control('start',undefined,choices[0]);const state=(await c.status()).state;assert.equal(state.phase,'failed');assert.equal(state.connectionFailure,'handshake');assert.equal(state.canSend,false);assert.equal(state.canStart,true);assert.equal(await readFile(path.join(f.configRoot,'receipts'),'utf8'),'1:1:true\n');assert(!c.isClosed)}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}});

test('native research EOF keeps sole owner until actual daemon exit without forced kill',{skip:process.platform==='win32'},async()=>{const f=await fixture('slow-exit');let c:NativeResearchAgentClient|undefined;const host={confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})};try{c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host);const closed=c.dispose();assert.equal(c.workerExited,false);await assert.rejects(NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host));await closed;assert.equal(c.workerExited,true);const reopened=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,host);await reopened.dispose()}finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}});

// Actual Rust fixture retains its independently initialized literature,
// scheduler and reviewed profiles while invoking this exact TS entry. No
// credentials, outside network or fixture imitation of the native RPC.
import {ApplicationClient,PreviewAvailability} from '../src/rpc';
import {readCoordinatorSnapshot} from '../src/coordinator_progress_model';
import {readCoordinatorHistorySnapshot} from '../src/coordinator_history_model';
const actual=process.env.LITSHOP_TEST_NATIVE_RESEARCH_DAEMON;
const delay=(ms:number)=>new Promise(r=>setTimeout(r,ms));
test('actual native research daemon runs main and manual ACP from VS Code exact owner transport',{skip:!actual,timeout:90000},async()=>{
 const env=(suffix:string)=>{const s=process.env['LITSHOP_TEST_NATIVE_RESEARCH_'+suffix];assert(s,'missing isolated Rust fixture field '+suffix);return s};
 const graphMode=process.env.LITSHOP_TEST_NATIVE_RESEARCH_GRAPH,residentMode=process.env.LITSHOP_TEST_NATIVE_RESEARCH_RESIDENT==='1',originalMode=process.env.LITSHOP_TEST_NATIVE_RESEARCH_ORIGINAL==='1',rebindMode=process.env.LITSHOP_TEST_NATIVE_RESEARCH_RESERVATION_REBIND==='1';assert(!originalMode||residentMode);assert(!rebindMode||residentMode&&!originalMode);
 const library=env('LIBRARY'),researchBase=env('BASE'),projectRoot=env('ROOT'),configRoot=env('CONFIG'),project={id:env('PROJECT'),generation:BigInt(env('GENERATION'))},taskId=env('TASK'),taskRevision=BigInt(env('TASK_REVISION')),reclaim=process.env.LITSHOP_TEST_NATIVE_RESEARCH_RECLAIM==='1';
 // Test-only telemetry: fixed labels, bounded enum projections and monotonic
 // timings. Never serialize provider messages, errors, IDs or raw views.
 const testStarted=performance.now(),elapsed=()=>Math.round(performance.now()-testStarted);
 const mode=residentMode?(originalMode?'resident-markdown':rebindMode?'resident-rebind':'resident-plaintext'):graphMode==='2'?'graph-proposal':graphMode==='1'?'graph-scope':reclaim?'reclaim':'normal';
 const trace=(stage:string,event:string,data:Record<string,unknown>={})=>console.log('[native-research-fixture] '+JSON.stringify({mode,stage,event,elapsedMs:elapsed(),...data}));
 const namedEnum=(values:object,value:unknown)=>typeof value==='number'&&Number.isInteger(value)&&typeof (values as Record<number,unknown>)[value]==='string'?(values as Record<number,string>)[value]:'unknown';
 const category=(value:unknown,allowed:readonly string[])=>value===undefined?'none':typeof value==='string'&&allowed.includes(value)?value:'unknown';
 const statusFacts=(s:NativeResearchStatus)=>({
   kind:category(s.kind,['coordinator','manual']),phase:category(s.state.phase,['disconnected','opening','ready','running','closing','closed','failed']),
   connectionFailure:category(s.state.connectionFailure,['launch','handshake','native_tools_unavailable','authentication_required','authentication_unavailable','authentication_declined','authentication_failed','load_unsupported','resume_unsupported','config_rejected','attach']),
   canSend:s.state.canSend,canStop:s.state.canStop,canStart:s.state.canStart,canClose:s.state.canClose,canReclaim:s.state.canReclaim,
   workerReaped:s.state.workerReaped,archiveFailed:s.state.archiveFailed,reclaim:category(s.state.reclaim,['requested','approved','rejected','consumed']),
   historyIssue:category(s.historyIssue,['missing','unavailable','limited'])
 });
 let lastStatus:ReturnType<typeof statusFacts>|undefined;
 let historyReadCount=0,historyTotalMs=0;
 type HistoryStep='open'|'coordinator'|'archive'|'release';
 let historyRead:{startMs:number;endMs?:number;step:HistoryStep;failureStep?:HistoryStep;outcome:'active'|'available'|'missing'|'unavailable'|'limited'|'error'}|undefined;
 const historyFacts=()=>({readCount:historyReadCount,totalMs:historyTotalMs,lastRead:historyRead});
 const poll=async<T>(stage:string,read:()=>Promise<T>,predicate:(value:T)=>boolean,facts:(value:T)=>Record<string,unknown>,deadline:string)=>{
   const startMs=elapsed();let polls=0,readStartedMs:number|undefined,lastReadMs:number|undefined,maxReadMs=0,last:Record<string,unknown>|undefined;
   let outcome='error';const transitions:{atMs:number;state:Record<string,unknown>}[]=[];
   trace(stage,'begin');
   try{
     for(let i=0;i<200;i++){
       polls++;readStartedMs=elapsed();
       const value=await read();
       lastReadMs=elapsed()-readStartedMs;maxReadMs=Math.max(maxReadMs,lastReadMs);readStartedMs=undefined;const next=facts(value);
       if(JSON.stringify(next)!==JSON.stringify(last)){transitions.push({atMs:elapsed(),state:next});if(transitions.length>8)transitions.shift();}
       last=next;
       if(predicate(value)){outcome='matched';return value;}
       await delay(100);
     }
     outcome='deadline';throw Error(deadline+' ('+stage+')');
   }finally{
     trace(stage,outcome,{durationMs:elapsed()-startMs,polls,lastReadMs,maxReadMs,unfinishedReadSinceMs:readStartedMs,last,transitions,lastStatus,history:historyFacts()});
   }
 };
 trace('fixture','begin');
 const launch=await canonicalNativeResearchLaunch({executable:actual!,library,researchBase},projectRoot,configRoot);
 let c:NativeResearchAgentClient|undefined,read:ApplicationClient|undefined;
 try{
  // Existing read-only Application RPC provides actual archived Coordinator
  // turns. It has no native owner capability and opens no scheduler writer.
  read=await ApplicationClient.connect({executable:actual!,library,researchBase,progressArchiveBase:configRoot},{preview:()=>PreviewAvailability.UNSUPPORTED});
  const projects=await read.studies();const selected=projects.projects.find(p=>p.id===project.id&&p.generation===project.generation);assert(selected,'exact fixture project');
  let allowed=false,launches=0,graphAllowed=false,graphReviews=0,residentAllowed=false,residentReviews=0,rebindReviews=0;
  c=await NativeResearchAgentClient.connect(launch,researchBase,project,{
   nativeOriginalEditor:originalMode,confirmResident:async r=>{residentReviews++;const a=r.request?.action;assert(a?.case!==undefined);
    if(a.case==='renew'&&a.value.reservationRebind){rebindReviews++;assert(rebindMode&&a.value.selection?.referenceIds.length===0&&r.preview.case==='association'&&r.preview.value.task?.reservationRebind&&r.preview.value.reservationRebind&&r.preview.value.references.length===0&&!r.preview.value.launch&&r.preview.value.reviewedPrompt===undefined)}
    return residentAllowed},
   confirmGraph:async r=>{graphReviews++;assert(r.request?.action.case!==undefined);return graphAllowed},
   confirmLaunch:async r=>{launches++;assert.equal(r.launch?.workspace,projectRoot);assert.equal(r.launch?.workingDirectory,undefined);assert.equal(r.launch?.osContained,false);return allowed},chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{delegate:reclaim||graphMode==='2'||residentMode}),
   readMainHistory:async status=>{
    const timing:NonNullable<typeof historyRead>={startMs:elapsed(),step:'open',outcome:'active'};
    historyRead=timing;historyReadCount++;
    try{
     const h=await read!.openResearchProgress(selected);
     try{
      timing.step='coordinator';const main=await readCoordinatorSnapshot(read!,h,Number(h.scope?.scheduleRevision));
      if(!main.main||main.main.conversationId!==status.conversationId){timing.outcome='unavailable';return {messages:[],historyIssue:'unavailable'}}
      timing.step='archive';const history=await readCoordinatorHistorySnapshot(read!,h,main);timing.outcome=history.availability;
      return {title:main.main.title??main.main.name,summary:main.main.summary,messages:history.turns.flatMap(t=>[{human:true,text:t.userText,complete:true},...(t.assistantText===undefined?[]:[{human:false,text:t.assistantText,complete:true}])]),...(history.availability==='available'?{}:{historyIssue:history.availability})}
     }catch(error){timing.failureStep=timing.step;throw error}
     finally{timing.step='release';await read!.releaseResearchProgress(h)}
    }catch(error){timing.failureStep??=timing.step;timing.outcome='error';throw error}
    finally{timing.endMs=elapsed();historyTotalMs+=timing.endMs-timing.startMs}
   }
  });
  const wait=(stage:string,predicate:(s:NativeResearchStatus)=>boolean)=>poll(stage,()=>c!.status(),predicate,s=>(lastStatus=statusFacts(s)),'actual native research state deadline');
  const start=async(name:string)=>{const choices=await c!.choices(),choice=choices.find(p=>p.name===name);assert(choice,`real fixture profile ${name}`);await c!.status();return c!.control('start',undefined,choice)};
  c.select({kind:'coordinator',title:selected.name,role:'coordinator'});
  if(residentMode){
   const source=(suffix:string)=>{const value=process.env['LITSHOP_TEST_NATIVE_RESIDENT_'+suffix];assert(value,'missing exact resident fixture field '+suffix);return value};
   const reference=source('REFERENCE'),unit=source('UNIT'),unitRevision=BigInt(source('UNIT_REVISION')),quote=source('QUOTE');
   assert(c.canControlResident);allowed=true;await start('Resident fixture Coordinator');await wait('resident-coordinator-ready',s=>s.state.canSend);await c.control('send','Delegate verifier');await wait('resident-delegation-complete',s=>s.state.canSend);
   const waitResident=(stage:string,predicate:(v:Awaited<ReturnType<NativeResearchAgentClient['residentView']>>)=>boolean,targetClaimId?:string)=>poll(stage,()=>c!.residentView(),predicate,v=>{
    const target=targetClaimId===undefined?undefined:v.claims.find(x=>x.claimId===targetClaimId);
    return {phase:v.live?namedEnum(NativeResidentPhase,v.live.phase):'absent',
     reservation:residentReservationState(v),hasCoordinator:!!v.coordinatorEpoch,taskChoices:v.taskChoices.length,claimCount:v.claims.length,
     targetClaimState:targetClaimId===undefined?'not-selected':target?namedEnum(NativeResidentClaimState,target.state):'absent',
     targetClaimGrade:target?namedEnum(NativeResidentClaimGrade,target.grade):'absent'};
   },'actual resident verifier state deadline');
   let view=await waitResident('resident-task-launchable',v=>v.taskChoices.some(t=>t.title==='Verify evidence'&&t.canLaunch));const makeLaunch=(v:typeof view)=>{const t=v.taskChoices.find(t=>t.title==='Verify evidence'&&t.canLaunch);assert(t&&v.coordinatorEpoch&&v.eligibleReferences.some(r=>r.referenceId===reference&&r.unitId===unit&&r.unitRevision===unitRevision));return {case:'launch' as const,value:{selection:{taskId:t.taskId,expectedTaskRevision:t.taskRevision,referenceIds:[reference],coordinatorEpoch:v.coordinatorEpoch},allowProfileAuth:false}}};
   if(rebindMode){
    // Reservation is persisted separately from any provider actor or source
    // scope. Close the actual Coordinator, retain the same task, and restart.
    const reservation=view.reservation,epoch=view.coordinatorEpoch;assert(reservation&&epoch&&residentReservationState(view)==='ready'&&!view.live);
    const oldView=view,oldLaunch=makeLaunch(view);
    await wait('resident-rebind-close-ready',s=>s.state.canClose);await c.control('close');await wait('resident-rebind-coordinator-reaped',s=>s.state.workerReaped&&s.state.canStart);
    view=await waitResident('resident-reservation-blocked',v=>!v.coordinatorEpoch&&residentReservationState(v)==='blocked');assert.deepEqual(view.reservation,reservation);assert.equal(view.taskChoices.length,0);assert(!view.live&&!residentActorScope(view));
    await assert.rejects(c.residentControl(oldView,oldLaunch));assert.equal(residentReviews,0);
    await start('Resident fixture Coordinator');await wait('resident-rebind-coordinator-ready',s=>s.state.canSend);
    view=await waitResident('resident-reservation-rebind',v=>residentReservationState(v)==='rebind');assert(view.coordinatorEpoch&&view.coordinatorEpoch!==epoch&&view.reservation?.taskId===reservation.taskId&&view.reservation.taskRevision===reservation.taskRevision&&!view.live);
    const exactRebind=(v:typeof view)=>{const t=v.taskChoices.find(t=>t.reservationRebind);assert(t?.canRenew&&!t.canLaunch&&v.coordinatorEpoch&&v.reservation?.taskId===t.taskId);return {case:'renew' as const,value:{reservationRebind:true,selection:{taskId:t.taskId,expectedTaskRevision:t.taskRevision,coordinatorEpoch:v.coordinatorEpoch,referenceIds:[] as string[]}}}};
    const proposed=exactRebind(view);await assert.rejects(c.residentControl(view,{...proposed,value:{...proposed.value,reservationRebind:false}}));await assert.rejects(c.residentControl(view,{...proposed,value:{...proposed.value,selection:{...proposed.value.selection,referenceIds:[reference]}}}));assert.equal(residentReviews,0);
    await assert.rejects(c.residentControl(view,proposed));assert.equal(rebindReviews,1);await assert.rejects(c.residentControl(view,proposed));
    residentAllowed=true;view=await c.residentView();const rebound=await c.residentControl(view,exactRebind(view));assert(rebound.outcome.case==='renewed'&&rebound.outcome.value.taskId===reservation.taskId&&rebound.outcome.value.taskRevision>reservation.taskRevision);assert.equal(rebindReviews,2);const reboundRevision=rebound.outcome.value.taskRevision;
    view=await waitResident('resident-reservation-ready',v=>residentReservationState(v)==='ready');assert(view.reservation?.taskId===reservation.taskId&&view.reservation.taskRevision===reboundRevision&&!view.live&&!residentActorScope(view));
    residentAllowed=false; // the subsequent real launch still requires a separate owner review
   }
   const launchReviewStart=residentReviews,first=makeLaunch(view);await assert.rejects(c.residentControl(view,first));assert.equal(residentReviews,launchReviewStart+1);await assert.rejects(c.residentControl(view,first));residentAllowed=true;view=await c.residentView();const launched=await c.residentControl(view,makeLaunch(view));assert(launched.outcome.case==='launched');
   view=await waitResident('resident-source-review',v=>v.live?.phase===NativeResidentPhase.NEEDS_SOURCE_REVIEW);const actorScope=residentActorScope(view);assert(actorScope);
   let exactSource:ReturnType<typeof deriveOriginalUtf8Selection>['source']={unitId:unit,unitRevision,attachmentId:source('ATTACHMENT'),attachmentVersion:BigInt(source('ATTACHMENT_VERSION')),attachmentSha256:source('ATTACHMENT_SHA256'),locator:{case:'plaintext',value:{byteOffset:0n,byteLength:Buffer.byteLength(quote,'utf8')}}};
   let displayFile:string|undefined;
   if(originalMode){
    assert(c.canOpenOriginalSource&&!read.capabilities.nativeResidentOriginalSelection);
    const prior=await c.residentOriginalList(view,reference),list=await c.residentOriginalList(view,reference);assert.notEqual(prior.listId,list.listId);
    const attachment=list.choices.find(x=>x.attachmentId===source('ATTACHMENT'));assert(attachment&&list.unitId===unit&&list.unitRevision===unitRevision);
    const kind=source('ORIGINAL_KIND');assert(kind==='plaintext'||kind==='markdown');assert.equal(attachment.kind,kind==='markdown'?NativeResidentOriginalKind.MARKDOWN:NativeResidentOriginalKind.PLAINTEXT);
    assert.equal(attachment.attachmentVersion,BigInt(source('ATTACHMENT_VERSION')));assert.equal(attachment.attachmentSha256,source('ATTACHMENT_SHA256'));assert.equal(attachment.byteLength,BigInt(source('ORIGINAL_BYTE_LENGTH')));
    await assert.rejects(c.residentOriginalOpen(prior,prior.choices[0].selectionId));
    const copy=await c.residentOriginalOpen(list,attachment.selectionId);assert(copy.choice&&copy.source);displayFile=copy.displayFile;
    await assert.rejects(c.residentOriginalOpen(list,attachment.selectionId));
    const file=await lstat(displayFile),bytes=await readFile(displayFile);assert(file.isFile()&&!file.isSymbolicLink()&&(file.mode&0o222)===0&&BigInt(bytes.length)===attachment.byteLength);
    assert(displayFile.startsWith(configRoot+path.sep)&&!displayFile.startsWith(library+path.sep));const bom=Number(source('UTF8_BOM_BYTES'));assert((bom===0||bom===3)&&copy.utf8BomBytes===bom);
    const byteOffset=Number(source('SOURCE_BYTE_OFFSET'));assert(Number.isSafeInteger(byteOffset)&&byteOffset>=bom&&byteOffset+Buffer.byteLength(quote)<=bytes.length);
    const utf8=new TextDecoder('utf-8',{fatal:true}),rawPrefix=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes.subarray(bom,byteOffset)),text=utf8.decode(bytes);
    const start=rawPrefix.length,end=start+quote.length;assert.equal(text.slice(start,end),quote);
    // Controlled document facade over bytes read from the real daemon COPY.
    // Native TextEditor conversion is exercised, not a claim of physical VS Code.
    const starts=[0];for(const m of text.matchAll(/\r\n|\n|\r/g))starts.push(m.index!+m[0].length);
    const positionAt=(offset:number)=>{let line=0;while(line+1<starts.length&&starts[line+1]<=offset)line++;return {line,character:offset-starts[line]}};
    const uri=pathToFileURL(displayFile).href;
    const editor={document:{uri:{scheme:'file',authority:'',toString:()=>uri},isClosed:false,isDirty:false,version:1,lineCount:starts.length,getText:()=>text,lineAt:()=>({range:{end:positionAt(text.length)}}),offsetAt:(p:{line:number;character:number})=>starts[p.line]+p.character},selections:[{start:positionAt(start),end:positionAt(end)}]} as unknown as Parameters<typeof captureNativeOriginalEditor>[1];
    const derived=captureNativeOriginalEditor({displayUri:uri,documentVersion:1,referenceId:copy.source.referenceId,unitId:copy.unitId,unitRevision:copy.unitRevision,attachmentId:copy.choice.attachmentId,attachmentVersion:copy.choice.attachmentVersion,originalSha256:copy.choice.attachmentSha256,originalByteLength:Number(copy.choice.byteLength),utf8BomBytes:bom,mediaType:kind==='markdown'?'text/markdown':'text/plain'},editor);
    assert.equal(derived.referenceId,reference);assert.equal(derived.selectedQuote,quote);assert(derived.source.locator?.case==='plaintext'&&derived.source.locator.value?.byteOffset===BigInt(byteOffset)&&derived.source.locator.value.byteLength===Buffer.byteLength(quote));exactSource=derived.source;
   }
   // Pending claims cannot be dispatched until source policy is reviewed;
   // cancellation is a distinct reviewed action on the exact journal row.
   const pending=await c.residentControl(view,{case:'queueClaim',value:{scope:actorScope,referenceId:reference,source:exactSource,selectedQuote:quote,claim:'Pending cancelled claim'}});
   assert(pending.outcome.case==='claimQueued');const pendingId=pending.outcome.value.claimId;view=await c.residentView();const pendingRow=view.claims.find(x=>x.claimId===pendingId);assert(pendingRow?.state===NativeResidentClaimState.PENDING);
   const cancelled=await c.residentControl(view,{case:'cancelClaim',value:{scope:actorScope,claimId:pendingId,expectedUpdatedSequence:pendingRow.updatedSequence}});assert(cancelled.outcome.case==='claimCancelled'&&cancelled.outcome.value.claimId===pendingId);
   view=await c.residentView();residentAllowed=false;await assert.rejects(c.residentControl(view,{case:'doiSource',value:{scope:actorScope,provider:NativeResidentDoiProvider.CROSSREF}}));residentAllowed=true;
   view=await c.residentView();const witness=residentActorScope(view);assert(witness);const local=await c.residentControl(view,{case:'localOnly',value:witness});assert(local.outcome.case==='localOnly');
   view=await waitResident('resident-local-only-idle',v=>v.live?.phase===NativeResidentPhase.IDLE);const exact=residentActorScope(view);assert(exact);
   const queued=await c.residentControl(view,{case:'queueClaim',value:{scope:exact,referenceId:reference,source:exactSource,selectedQuote:quote,claim:'Measurement reported was 42.'}});
   assert(queued.outcome.case==='claimQueued');const claimId=queued.outcome.value.claimId;view=await waitResident('resident-claim-assessed',v=>v.claims.some(x=>x.claimId===claimId&&x.state===NativeResidentClaimState.ASSESSED),claimId);assert(view.claims.some(x=>x.claimId===claimId&&x.grade===NativeResidentClaimGrade.SUPPORTED));
   // Independent ordinary application RPC -> shared presentation DTO.
   // Neither the active actor nor original selected quote can be recovered
   // from tag86, and an earlier/released view cannot be reused.
   assert(read.canReadResearchEvidence&&!read.capabilities.nativeResidentVerification&&!read.capabilities.mutation);
   const h=await read.openResearchProgress(selected);
   try{
    const refs=await read.readResearchEvidence(h,ResearchEvidenceSelection.REFERENCES);assert(refs.selection==='references');const row=refs.rows.find(x=>x.referenceId===reference);assert(row?.association==='attached_exact'&&row.claimCount===2&&row.verification?.bibliography==='insufficient_evidence'&&row.verification.original==='not_established'&&row.verification.officialReceipts===0);
    const claims=await read.readResearchEvidence(h,ResearchEvidenceSelection.CLAIMS);assert(claims.selection==='claims'&&claims.total===2&&claims.rows.length===2);
    const assessed=claims.rows.find(x=>x.state==='assessed');assert(assessed?.grade==='supported'&&assessed.sourceAvailability==='current_exact_manifest'&&assessed.observedTurn&&assessed.claimPreview==='Measurement reported was 42.');const unassessed=claims.rows.find(x=>x.state==='unassessed');assert(unassessed?.unavailable==='owner_cancelled'&&!unassessed.grade&&!unassessed.observedTurn);
    const projected=JSON.stringify(claims);assert(!projected.includes(quote)&&!projected.includes('sessionEpoch')&&!projected.includes('profile')&&!projected.includes('attachmentId')&&!projected.includes(actorScope.actor!.sessionEpoch));
    await assert.rejects(read.readResearchEvidence({...h},ResearchEvidenceSelection.CLAIMS));
   }finally{await read.releaseResearchProgress(h)}
   await assert.rejects(read.readResearchEvidence(h,ResearchEvidenceSelection.CLAIMS));
   assert(view.live?.actor&&view.live.attemptId);const stop=await c.residentControl(view,{case:'stop',value:{taskId:view.live.taskId,expectedTaskRevision:view.live.taskRevision,attemptId:view.live.attemptId,actor:view.live.actor}});assert(stop.outcome.case==='stopAccepted');await waitResident('resident-stopped',v=>v.live?.phase===NativeResidentPhase.STOPPED);
   if(displayFile)await assert.rejects(lstat(displayFile),{code:'ENOENT'});
   await wait('resident-coordinator-close-ready',s=>s.state.canClose);await c.control('close');await wait('resident-coordinator-reaped',s=>s.state.workerReaped);await c.dispose();await c.whenExited();return;
  }
  if(graphMode==='2'){
   assert(c.canControlGraph);let view=await c.graphView();assert.equal(view.latestRevision,0n);allowed=true;await start('Graph fixture Coordinator');await wait('graph-coordinator-ready',s=>s.state.canSend);
   const sent=await c.control('send','Propose graph');assert(sent.applied&&sent.admittedTurn);await wait('graph-proposal-complete',s=>s.state.canSend);
   view=await c.graphView();const pending=view.proposals.find(p=>p.state===NativeGraphProposalState.PENDING);assert(pending&&pending.baseRevision===0n&&pending.edits.length===5);assert(view.taskLabels.some(t=>t.title==='Graph source')&&view.taskLabels.some(t=>t.title==='Graph target'));
   const decision={case:'proposalDecision' as const,value:{proposalId:pending.proposalId,expectedProposalRevision:pending.revision,apply:true}};
   await assert.rejects(c.graphControl(view,decision));assert.equal(graphReviews,1);await assert.rejects(c.graphControl(view,decision));view=await c.graphView();assert.equal(view.latestRevision,0n);
   graphAllowed=true;const applied=await c.graphControl(view,decision);assert.equal(applied.outcome.case,'proposal');assert(applied.outcome.case==='proposal');assert.equal(applied.outcome.value.state,NativeGraphProposalState.APPLIED);assert.equal(applied.outcome.value.graphRevision,1n);assert.equal(applied.outcome.value.pinnedTaskIds.length,0);
   await assert.rejects(c.graphControl(view,decision));view=await c.graphView(0n,0,1n);assert(view.graph&&view.graph.tasks.length===2&&view.graph.tasks.every(t=>t.pending&&t.taskRevision>0n));const pin={case:'pinTasks' as const,value:{graphRevision:1n,items:view.graph.tasks.map(t=>({taskId:t.taskId,expectedTaskRevision:t.taskRevision}))}};
   const pins=await c.graphControl(view,pin);assert(pins.outcome.case==='pins'&&pins.outcome.value.items.length===2&&pins.outcome.value.items.every(p=>p.graphRevision===1n));await assert.rejects(c.graphControl(view,pin));assert.equal(graphReviews,3);
   view=await c.graphView(0n,0,1n);assert(view.graph?.tasks.every(t=>t.savedGraphRevision===1n&&t.pending));
   // Independent ordinary read RPC exposes exact persisted saved pins, no owner authority.
   const h=await read.openResearchProgress(selected);try{const page=await read.readResearchProgress(h,{case:'tasks',value:{}});assert(page.rows.case==='tasks');const rows=page.rows.value.rows.filter(t=>['Graph source','Graph target'].includes(t.title));assert.equal(rows.length,2);assert(rows.every(r=>r.graphPin?.graphRevision===1n));}finally{await read.releaseResearchProgress(h)}
   await wait('graph-coordinator-close-ready',s=>s.state.canClose);await c.control('close');await wait('graph-coordinator-reaped',s=>s.state.workerReaped);await c.dispose();await c.whenExited();return;
  }
  if(graphMode==='1'){
   assert(c.canControlGraph);let v=await c.graphView();const coordinator=v.roleChoices.find(r=>r.role===ResearchRole.COORDINATOR),child=v.roleChoices.find(r=>r.role!==ResearchRole.COORDINATOR);assert(coordinator?.selectionId&&child?.selectionId);
   const set=(view:typeof v)=>{const co=view.roleChoices.find(r=>r.role===ResearchRole.COORDINATOR),ch=view.roleChoices.find(r=>r.role!==ResearchRole.COORDINATOR);assert(co?.selectionId&&ch?.selectionId);return {case:'setScope' as const,value:{expectedScopeRevision:view.scopeState?.revision,coordinatorSelectionId:co.selectionId,childSelectionIds:[ch.selectionId],topology:true,taskRules:false,roleTemplate:false,maxPins:1}}};
   await assert.rejects(c.graphControl(v,set(v)));assert.equal(graphReviews,1);v=await c.graphView();assert(!v.scopeState?.active);
   graphAllowed=true;const applied=await c.graphControl(v,set(v));assert.equal(applied.outcome.case,'scopeState');v=await c.graphView();assert(v.scopeState?.active);const revision=v.scopeState.revision;
   const revoked=await c.graphControl(v,{case:'revokeScope',value:{expectedScopeRevision:revision}});assert.equal(revoked.outcome.case,'scopeState');v=await c.graphView();assert(v.scopeState&&!v.scopeState.active&&!v.scopeState.policy);assert.equal(graphReviews,3);
  }
  await assert.rejects(start(reclaim?'Reclaim fixture Coordinator':'Native synthetic ACP'));assert.equal(launches,1);allowed=true;await start(reclaim?'Reclaim fixture Coordinator':'Native synthetic ACP');await wait('coordinator-ready',s=>s.state.canSend);
  if(!reclaim){const sent=await c.control('send','Synthetic main message');assert(sent.applied&&sent.historyPending&&!sent.historyPersisted);await wait('main-send-admitted',s=>s.state.canStop);await c.control('stop');await wait('main-stopped-ready',s=>s.state.canSend);const stored=await wait('main-history-persisted',s=>s.messages.some(m=>m.human&&m.text==='Synthetic main message'));assert(stored.messages.some(m=>m.human&&m.text==='Synthetic main message'));}
  c.select({kind:'manual',title:'Terminal fixture',role:'verifier',taskId,taskRevision});await start('Native synthetic ACP');await wait('manual-ready',s=>s.state.canSend);
  const text='Synthetic manual persisted';const receipt=await c.control('send',text);assert(receipt.applied&&receipt.historyPersisted&&receipt.admittedTurn);const stored=await wait('manual-history-persisted',s=>s.state.canSend&&s.messages.some(m=>m.human&&m.text===text)&&s.messages.some(m=>!m.human));assert(stored.messages.length>=2);
  if(reclaim){await wait('manual-reclaim-ready',s=>s.state.canReclaim);const r=await c.control('reclaim','Review terminal evidence');assert(r.applied&&r.reclaimId);const result=await wait('manual-reclaim-consumed',s=>s.state.reclaim==='consumed'&&s.state.workerReaped);assert(!result.state.canStart&&!result.state.canSend);}else{await c.control('close');await wait('manual-close-reaped',s=>s.state.workerReaped);await start('Native synthetic ACP');const reopened=await wait('manual-reopened-ready',s=>s.state.canSend);assert(reopened.messages.some(m=>m.human&&m.text===text));await c.control('close');await wait('manual-reopened-reaped',s=>s.state.workerReaped)}
  c.select({kind:'coordinator',title:selected.name,role:'coordinator'});await wait('coordinator-close-ready',s=>s.state.canClose);await c.control('close');await wait('coordinator-reaped',s=>s.state.workerReaped);
  await c.dispose();await c.whenExited();assert(c.workerExited);
 }finally{trace('fixture','cleanup',{lastStatus,history:historyFacts()});await c?.dispose();await c?.whenExited();await read?.dispose()}
});

test('native graph framed owner exact review: scope deny/apply/revoke and forged reverse rejection',{skip:process.platform==='win32'},async()=>{
 for(const mode of ['graph','graph-forged']){
  const f=await fixture(mode);let c:NativeResearchAgentClient|undefined;
  try{let approved=false,reviews=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmGraph:async()=>{reviews++;return approved},confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);assert(c.canControlGraph);
   let v=await c.graphView();const action=(v:Awaited<ReturnType<NativeResearchAgentClient["graphView"]>>)=>({case:'setScope' as const,value:{expectedScopeRevision:v.scopeState?.revision,coordinatorSelectionId:v.roleChoices[0].selectionId!,childSelectionIds:[v.roleChoices[1].selectionId!],topology:true,taskRules:false,roleTemplate:false,maxPins:1}});
   await assert.rejects(c.graphControl(v,{...action(v),value:{...action(v).value,coordinatorSelectionId:randomUUID()}})); // malformed local selection consumes the local review only if sent
   v=await c.graphView();await assert.rejects(c.graphControl(v,action(v)));
   if(mode==='graph-forged'){assert.equal(reviews,0);assert(c.isClosed);continue}
   assert.equal(reviews,1);v=await c.graphView();assert(!v.scopeState);approved=true;await c.graphControl(v,action(v));v=await c.graphView();assert(v.scopeState?.active);await c.graphControl(v,{case:'revokeScope',value:{expectedScopeRevision:v.scopeState!.revision}});v=await c.graphView();assert(v.scopeState&&!v.scopeState.active&&!v.scopeState.policy);assert.equal(reviews,3);c.select(historical);assert(!c.canControlGraph);await assert.rejects(c.graphView());
  }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
 }
});

test('native resident actual framed transport: precise actor approval, one-use review, forged reverse denied and no manual scope',{skip:process.platform==='win32'},async()=>{
 for(const mode of ['resident','resident-forged']){
  const f=await fixture(mode);let c:NativeResearchAgentClient|undefined;
  try{let approved=false,reviews=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmResident:async()=>{reviews++;return approved},confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);assert(c.canControlResident);
   let v=await c.residentView();let action={case:'localOnly' as const,value:residentActorScope(v)!};assert(action.value.actor);await assert.rejects(c.residentControl(v,action));
   if(mode==='resident-forged'){assert.equal(reviews,0);assert(c.isClosed);continue}
   assert.equal(reviews,1);await assert.rejects(c.residentControl(v,action));v=await c.residentView();assert(!v.live?.localOnly);approved=true;action={case:'localOnly',value:residentActorScope(v)!};await c.residentControl(v,action);assert.equal(reviews,2);v=await c.residentView();assert(v.live?.localOnly);c.select(historical);assert(!c.canControlResident);await assert.rejects(c.residentView());
  }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
 }
});

test('native resident rebind framed review cannot be reclassified as source renewal even with a recomputed digest',{skip:process.platform==='win32'},async()=>{
 for(const mode of ['resident-rebind','resident-rebind-forged']){
  const f=await fixture(mode);let c:NativeResearchAgentClient|undefined;
  try{let approved=false,reviews=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmResident:async r=>{reviews++;assert(r.preview.case==='association'&&r.preview.value.reservationRebind&&r.preview.value.references.length===0&&!r.preview.value.launch&&r.request?.action.case==='renew'&&r.request.action.value.reservationRebind);return approved},confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);
   let v=await c.residentView();assert.equal(residentReservationState(v),'rebind');const task=v.reservation;assert(task&&v.coordinatorEpoch&&!v.live);
   const action={case:'renew' as const,value:{reservationRebind:true,selection:{taskId:task.taskId,expectedTaskRevision:task.taskRevision,coordinatorEpoch:v.coordinatorEpoch,referenceIds:[]}}};
   await assert.rejects(c.residentControl(v,{...action,value:{...action.value,reservationRebind:false}}));assert.equal(reviews,0);
   await assert.rejects(c.residentControl(v,action));
   if(mode==='resident-rebind-forged'){assert.equal(reviews,0);assert(c.isClosed);continue}
   assert.equal(reviews,1);await assert.rejects(c.residentControl(v,action));approved=true;v=await c.residentView();const result=await c.residentControl(v,action);assert(result.outcome.case==='renewed'&&result.outcome.value.taskId===task.taskId&&result.outcome.value.taskRevision>task.taskRevision);assert.equal(reviews,2);
   v=await c.residentView();assert.equal(residentReservationState(v),'ready');assert(v.reservation?.taskId===task.taskId&&v.reservation.taskRevision===2n&&!v.live&&!residentActorScope(v));await assert.rejects(c.residentControl(v,action));
  }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
 }
});

test('native resident malformed reverse launch revision is denied before the native owner review',{skip:process.platform==='win32'},async()=>{
 const f=await fixture('resident-zero-revision');let c:NativeResearchAgentClient|undefined;
 try{let reviews=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmResident:async()=>{reviews++;return true},confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const v=await c.residentView(),t=v.taskChoices[0];assert(t.canLaunch&&v.coordinatorEpoch);
  await assert.rejects(c.residentControl(v,{case:'launch',value:{selection:{taskId:t.taskId,expectedTaskRevision:t.taskRevision,referenceIds:[],coordinatorEpoch:v.coordinatorEpoch},allowProfileAuth:false}}));assert.equal(reviews,0);assert(c.isClosed);
 }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

test('native resident forged DOI disclosure with valid recomputed digest never reaches owner modal',{skip:process.platform==='win32'},async()=>{
 const f=await fixture('resident-forged-doi');let c:NativeResearchAgentClient|undefined;
 try{let reviews=0;c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{confirmResident:async()=>{reviews++;return true},confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);const v=await c.residentView(),scope=residentActorScope(v);assert(scope);
  await assert.rejects(c.residentControl(v,{case:'doiSource',value:{scope,provider:NativeResidentDoiProvider.CROSSREF}}));assert.equal(reviews,0);assert(c.isClosed);
 }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

test('actual framed native original list/open has one-use aliases, exact copy receipt and no forged path',{skip:process.platform==='win32'},async()=>{
 for(const mode of ['resident-original','resident-original-forged']){
  const f=await fixture(mode);let c:NativeResearchAgentClient|undefined;
  try{c=await NativeResearchAgentClient.connect(f.launch,f.researchBase,f.project,{nativeOriginalEditor:true,confirmResident:async()=>true,confirmLaunch:async()=>true,chooseWorkflow:async()=>create(NativeResearchWorkflowSchema,{}),readMainHistory:async()=>({messages:[]})});c.select(main);assert(c.canOpenOriginalSource);
   const v=await c.residentView(),ref=v.live!.references[0];assert(ref.manifestSha256);await assert.rejects(c.residentOriginalList(v,randomUUID()));
   const old=await c.residentOriginalList(v,ref.referenceId),fresh=await c.residentOriginalList(v,ref.referenceId);await assert.rejects(c.residentOriginalOpen(old,old.choices[0].selectionId));
   if(mode.endsWith('forged')){await assert.rejects(c.residentOriginalOpen(fresh,fresh.choices[0].selectionId));continue}
   const copy=await c.residentOriginalOpen(fresh,fresh.choices[0].selectionId);assert(copy.choice&&copy.source);await assert.rejects(c.residentOriginalOpen(fresh,fresh.choices[0].selectionId));
   const text=await readFile(copy.displayFile,'utf8'),selection='重复 evidence',start=text.lastIndexOf(selection),uri=pathToFileURL(copy.displayFile).href;
   const exact=deriveOriginalUtf8Selection({displayUri:uri,documentVersion:1,referenceId:copy.source.referenceId,unitId:copy.unitId,unitRevision:copy.unitRevision,attachmentId:copy.choice.attachmentId,attachmentVersion:copy.choice.attachmentVersion,originalSha256:copy.choice.attachmentSha256,originalByteLength:Number(copy.choice.byteLength),utf8BomBytes:0,mediaType:'text/markdown'},{uri,version:1,dirty:false,closed:false,text,ranges:[{startUtf16:start,endUtf16:start+selection.length}]});
   assert.equal(exact.selectedQuote,selection);assert(exact.source.locator?.case==='plaintext'&&exact.source.locator.value.byteOffset===BigInt(Buffer.byteLength(text.slice(0,start))));c.select(historical);assert(!c.canOpenOriginalSource);await assert.rejects(c.residentOriginalList(v,ref.referenceId));
  }finally{await c?.dispose();await rm(f.dir,{recursive:true,force:true})}
 }
});


test('native research click during actual bridge status poll is explicitly declined without replay',{timeout:5000},async()=>{
 const ready:NativeResearchStatus={kind:'coordinator',role:'coordinator',title:'Research',messages:[],hasMore:false,state:{phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:false,workerReaped:false,archiveFailed:false}};
 let reads=0,entered!:()=>void,release!:()=>void,published!:()=>void;
 const polling=new Promise<void>(r=>entered=r),hold=new Promise<void>(r=>release=r),fresh=new Promise<void>(r=>published=r);
 const controls:string[]=[],warnings:string[]=[],views:NativeResearchView[]=[];
 const client:NativeResearchPort<{name:string}>={isClosed:false,choices:async()=>[],status:async()=>{if(++reads===2){entered();await hold}return ready},control:async(op,text)=>{controls.push(op+':'+text);return {applied:true,admittedTurn:1n,historyPersisted:true}}};
 const bridge=new NativeResearchBridge(client,'zh-CN',async()=>undefined,async()=>undefined,v=>{views.push(v);if(v.revision===2&&!v.busy)published()},w=>warnings.push(w));
 const send=(revision:number,text:string)=>bridge.receive({version:1,type:'nativeResearch.intent',revision,operation:'send',text});
 try{
  await bridge.receive({version:1,type:'nativeResearch.ready'});assert.equal(views.at(-1)?.revision,1);
  await polling;await send(1,'retained draft');assert.deepEqual(controls,[]);assert.deepEqual(warnings,[]);
  release();await fresh;assert.deepEqual(warnings,['stale']);assert.deepEqual(controls,[]);
  assert.equal(views.at(-1)?.state.canSend,true);
  await send(2,'retained draft');assert.deepEqual(controls,['send:retained draft']);assert.equal(views.at(-1)?.clearDraft,'retained draft');
 }finally{release();bridge.dispose()}
});
