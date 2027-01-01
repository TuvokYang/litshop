// Synthetic local peer for lifecycle/negative tests. Never shipped in the extension.
import path from 'node:path';
import {createHash} from 'node:crypto';
import {create,toBinary} from '@bufbuild/protobuf';
import {ReviewMetadataMutationSchema, ResearchProgressEventKind, ResearchHandoffEndpointKind, ResearchHandoffDirection, ResearchHandoffKind, ResearchHandoffState, CoordinatorPageKind, CoordinatorRecordedPhase, CoordinatorHistoryOrigin, ResearchArchiveAvailability, ResearchTaskStatus, ResearchTodoStatus, ResearchRole, ResearchWorkCoverage, ResearchTurnOutcome, ResearchTokenBasis, TaskCompletionOutcome} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import { FrameDecoder, encode, PreviewAvailability, DocumentKind, MutationDisposition, RecoveryState, RecoveryAction } from '../src/rpc';
const args=process.argv.slice(2);
if(args.length<2||args[0]!=='--library'||!path.isAbsolute(args[1]))process.exit(91);
let tail=args.slice(2),research=false,archive=false;
if(tail[0]==='--research-base'&&path.isAbsolute(tail[1]??'')){research=true;tail=tail.slice(2);}
if(tail[0]==='--research-progress-archive-base'&&path.isAbsolute(tail[1]??'')){archive=true;tail=tail.slice(2);}
const writer=tail.length===2&&tail[0]==='--metadata-writes'&&tail[1]==='allow';
if(tail.length&&!writer)process.exit(91);
const mode=path.basename(args[1]);
let id=0n;let reverseId=0n;
const reply=(case_: string,value:object,forcedId=id)=>{
  process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId:forcedId,result:{case:case_,value}} as never}}));
};
const owner='e0f8d148-203a-4077-8f65-0e7b652e5315';
let activeWriter=writer;
const cap=()=>reply('capabilities',{protocolVersion:1,libraryRead:true,researchRead:research,...(research&&mode.startsWith('progress')&&mode!=='progress-legacy'?{researchProgress:true,researchProgressSession:progressSession,researchProgressMaxViews:2,researchProgressMaxPage:32,researchProgressIdleMs:300000,researchProgressEvents:mode.startsWith("progress-events")||mode.startsWith("progress-coordinator-events"),researchCoordinatorProgress:mode.startsWith("progress-coordinator"),researchProgressCoordinatorEvents:mode.startsWith("progress-coordinator-events"),researchHandoffHistory:mode.startsWith('progress-handoff')||mode.startsWith('progress-board-signal'),researchBoardSignals:mode.startsWith('progress-board-signal'),researchTaskHistory:archive&&mode.startsWith("progress-task-history")}:{}),maxFrameBytes:512*1024,maxPage:64,hostPdfPreview:PreviewAvailability.UNSUPPORTED,...(mode==='unsolicited-inbound-mcp'?{inboundMcpOwner:true,inboundMcpSession:owner}:mode==='unsolicited-inbound-mcp-session'?{inboundMcpSession:owner}:{}),...((activeWriter&&mode!=='writer-denied')||mode==='unsolicited-writer'?{mutation:true,committedEventPoll:true,ownerSession:owner,metadataRecovery:mode.startsWith('recovery')&&mode!=='recovery-legacy'}:{})});
let pending:any;let recoveryPending:any;let recoveryStatus:any;let saved:any;let seq=0n;const epoch='4a2c5014-6277-4506-8c92-fbd5ac47b082';const sha='1'.repeat(64);
const fixedItem={id:'00000000-0000-0000-0000-000000000001',title:'Synthetic item',revision:7n};
const editable={title:fixedItem.title,creators:['Synthetic author'],tags:[],collections:[]};
const progressSession='00000000-0000-4000-8000-000000000011';
const projectId='00000000-0000-4000-8000-000000000012';
const taskA='00000000-0000-4000-8000-000000000021',taskB='00000000-0000-4000-8000-000000000022';
const attemptId='00000000-0000-4000-8000-000000000031';
const coordinatorMainId='00000000-0000-4000-8000-000000000099',coordinatorTodoId='00000000-0000-4000-8000-000000000098';
const projectSummary={id:projectId,name:'Actual synthetic research',generation:5n,references:0};
const scope={viewId:'00000000-0000-4000-8000-000000000013',projectId,projectGeneration:5n,scheduleRevision:12n,scheduleSha256:'7'.repeat(64)};
const counts=(done:number,total:number)=>({done,total});
const times={createdMs:1700000000000n,updatedMs:1700000001000n,attemptCount:1n,lastRun:attemptId,startedMs:1700000000001n,endedMs:1700000001000n};
const measured={attemptId,coverage:ResearchWorkCoverage.PARTIAL,measuredMs:33n,observedIntervals:1n,clockEpochs:1n,agentTimeUnknown:true};
const actualAgent={profileId:'00000000-0000-4000-8000-000000000033',profileRevision:1n,profileName:'Actual profile',role:{projectId,projectGeneration:5n,bindingId:'00000000-0000-4000-8000-000000000034',bindingRevision:1n,name:'Scientific verifier',role:ResearchRole.VERIFIER}};
const turn={attemptId,sessionEpoch:'00000000-0000-4000-8000-000000000035',telemetryId:'00000000-0000-4000-8000-000000000036',turn:1n,projectGeneration:5n,startedMs:1700000000001n,endedMs:1700000001000n,outcome:ResearchTurnOutcome.COMPLETED,statistics:{tokens:{read:12n,write:5n},tokenBasis:ResearchTokenBasis.PROVIDER_TURN,observedModelCalls:1n,elapsedMs:999n}};
const taskRows=[{id:taskA,revision:3n,title:'Coordinator task',status:ResearchTaskStatus.CLAIMED,todoProgress:counts(0,1),resultUsable:false},{id:taskB,revision:4n,title:'Interrupted task',parentId:taskA,status:ResearchTaskStatus.INTERRUPTED,todoProgress:counts(1,1),times,actualAttemptAgent:actualAgent,effectiveWork:measured,latestRecordedTurn:turn,resultUsable:false}];
const todoRows=[{id:'00000000-0000-4000-8000-000000000041',taskId:taskA,title:'Waiting evidence',revision:1n,status:ResearchTodoStatus.PENDING},{id:'00000000-0000-4000-8000-000000000042',taskId:taskB,title:'Actual finished evidence',revision:1n,status:ResearchTodoStatus.DONE,startedMs:times.startedMs,endedMs:times.endedMs,effectiveWork:measured}];
const attemptRows=[{taskId:taskB,attemptId,claimRevision:2n,status:ResearchTaskStatus.INTERRUPTED,claimedMs:times.createdMs,startedMs:times.startedMs,endedMs:times.endedMs,actualAgent,effectiveWork:measured,latestRecordedTurn:turn}];
let progressOpen=false;let progressReads=0;
const decoder=new FrameDecoder(frame=>{
  const d=frame.direction;
  if(d.case==='hostResponse'){
    if(d.value.requestId!==reverseId||d.value.result.case!=='preview'||d.value.result.value.availability!==PreviewAvailability.UNSUPPORTED)process.exit(92);
    cap();return;
  }
  if(d.case!=='applicationRequest'||d.value.requestId<=id)process.exit(93);
  id=d.value.requestId;
  if(d.value.method.case==='initialize'){
    if(d.value.method.value.protocolVersion!==1||!d.value.method.value.host?.previewCapability||d.value.method.value.host.openDocument)process.exit(94);
    if(mode==='hang-init')return;
    reverseId=1n;
    process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:reverseId,method:{case:'previewCapability',value:{kind:DocumentKind.PDF}}}}}));
    return;
  }
  if(mode==='hang')return;
  if(mode==='exit')process.exit(0);
  if(mode==='wrong-id'){reply('itemPage',{items:[]},id+1n);return;}
  if(mode==='oversize'){process.stdout.write(Buffer.from([0,8,0,1]));return;}
  if(mode==='duplicate-id'){process.stdout.write(Buffer.from([0,0,0,8,0x12,0x06,0x08,1,0x08,2,0x22,0]));return;}
  const method=d.value.method;
  if(method.case==='listResearch'){if(!research)process.exit(113);reply('researchPage',{projects:[projectSummary]});return;}
  if(method.case==='openResearchProgress'){
    if(!research||!mode.startsWith('progress')||mode==='progress-legacy'||method.value.progressSession!==progressSession||method.value.projectId!==projectId||method.value.expectedProjectGeneration!==5n||progressOpen)process.exit(114);
    progressOpen=true;reply('researchProgressOpened',{scope,projectName:projectSummary.name,scheduleInitialized:true,totalTasks:2,totalTodos:2,totalAttempts:1,taskProgress:counts(0,2),todoProgress:counts(1,2)});return;
  }
  if(method.case==='readBoardSignals'){
    const v=method.value;if(!progressOpen||!mode.startsWith('progress-board-signal')||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.afterSequence>12n||v.limit<1||v.limit>32)process.exit(124);
    const rows=[10n,11n].filter(sequence=>sequence>v.afterSequence).map(sequence=>({eventId:'00000000-0000-4000-8000-'+String(Number(sequence)+70).padStart(12,'0'),projectGeneration:5n,sequence,revision:11n,source:{kind:ResearchHandoffEndpointKind.TASK,participantId:taskA,revision:3n,attemptId},target:{kind:ResearchHandoffEndpointKind.TASK,participantId:mode.endsWith('malformed')?taskA:taskB,revision:4n},direction:ResearchHandoffDirection.OUTGOING,kind:ResearchHandoffKind.RESULT,state:ResearchHandoffState.QUEUED,summary:'Actual frozen typed result signal',createdMs:times.createdMs,updatedMs:times.updatedMs,route:{outputPort:'result_ready',inputSlot:'verification_input',graphRevision:1n,schemaKind:2,schemaVersion:1,sourceTurn:2n,originProtocol:1,sourceSessionEpoch:turn.sessionEpoch}}));
    reply('boardSignalsPage',{scope,afterSequence:v.afterSequence,highWaterSequence:12n,rows:rows.slice(0,v.limit),...(rows.length>v.limit?{nextAfterSequence:rows[v.limit-1].sequence}:{})});return;
  }
  if(method.case==='readHandoffHistory'){
    const v=method.value,eventId='00000000-0000-4000-8000-000000000071';
    if(!progressOpen||!mode.startsWith('progress-handoff')||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.scope.scheduleSha256!==scope.scheduleSha256||!([taskA,taskB].includes(v.participantId))||v.limit<1||v.limit>32||v.eventId!==undefined&&(v.eventId!==eventId||v.limit!==1||v.afterSequence!==0n))process.exit(123);
    const row={eventId,projectGeneration:5n,sequence:10n,revision:11n,source:{kind:ResearchHandoffEndpointKind.TASK,participantId:taskA,revision:3n},target:{kind:ResearchHandoffEndpointKind.TASK,participantId:mode==='progress-handoff-malformed'?taskA:taskB,revision:4n},direction:v.participantId===taskA?ResearchHandoffDirection.OUTGOING:ResearchHandoffDirection.INCOMING,kind:ResearchHandoffKind.RESULT,state:ResearchHandoffState.HOST_ACKNOWLEDGED,summary:'Synthetic typed handoff',createdMs:times.createdMs,updatedMs:times.updatedMs,attempts:1,referenceCount:0,artifactCount:1,todoCount:0,...(v.eventId?{detail:{references:[],artifacts:[{relativePath:'results/data.csv',sha256:'a'.repeat(64)}],remainingTodoIds:[]}}:{})};
    reply('handoffHistoryPage',{scope,participantId:v.participantId,rows:v.afterSequence>=10n?[]:[row]});return;
  }
  if(method.case==='readCoordinatorProgress'){
    const v=method.value;
    if(!progressOpen||!mode.startsWith('progress-coordinator')||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.scope.scheduleSha256!==scope.scheduleSha256||v.limit<1||v.limit>32)process.exit(122);
    const mainId=coordinatorMainId,withEvents=mode.startsWith('progress-coordinator-events');
    const coordinatorRole={...actualAgent.role,role:ResearchRole.COORDINATOR,name:'Main coordinator'};
    const main={conversationId:mainId,revision:12n,recordedPhase:CoordinatorRecordedPhase.ACTIVE,profileId:actualAgent.profileId,profileRevision:1n,role:coordinatorRole,updatedMs:withEvents?1700000003000n:times.updatedMs,
      title:{value:'研究',sequence:8n,committedMs:times.createdMs,sourceProjectGeneration:5n,sourceProfileId:actualAgent.profileId,sourceProfileRevision:1n,sourceRole:coordinatorRole},
      ownChecklistProgress:counts(1,1)};
    const checklist=[{id:coordinatorTodoId,title:'核对',revision:withEvents?11n:9n,status:ResearchTodoStatus.DONE,createdMs:times.createdMs,updatedMs:withEvents?1700000002000n:times.updatedMs,endedMs:withEvents?1700000002000n:times.updatedMs}];
    const delegations=[{childTaskId:mode==='progress-coordinator-bad'?mainId:taskB,sourceConversationId:mainId,sequence:withEvents?12n:10n,createdMs:withEvents?1700000003000n:times.updatedMs,sourceRole:coordinatorRole,targetRole:actualAgent.role}];
    const absent=mode==='progress-coordinator-absent';
    const values=absent?[]:v.selection===CoordinatorPageKind.CHECKLIST?checklist:delegations;
    const page=values.slice(v.offset,v.offset+v.limit);
    reply('coordinatorProgressPage',{scope,main:absent?undefined:main,selection:v.selection,offset:v.offset,total:values.length,
      checklist:v.selection===CoordinatorPageKind.CHECKLIST?page:[],delegations:v.selection===CoordinatorPageKind.DELEGATIONS?page:[]});
    return;
  }
  if(method.case==='readResearchProgressEvents'){
    const v=method.value;
    if(mode.startsWith('progress-coordinator-events')){
      if(!progressOpen||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.scope.scheduleSha256!==scope.scheduleSha256)process.exit(124);
      const main=coordinatorMainId;
      const rows=[{sequence:10n,timeMs:1700000001000n,kind:ResearchProgressEventKind.COORDINATOR_RESERVED,taskId:'',coordinatorConversationId:main},
        {sequence:11n,timeMs:1700000002000n,kind:ResearchProgressEventKind.COORDINATOR_TODO_STATUS,taskId:'',coordinatorConversationId:main,todoId:coordinatorTodoId,todoStatus:ResearchTodoStatus.DONE,coordinatorOwner:true},
        {sequence:12n,timeMs:1700000003000n,kind:ResearchProgressEventKind.COORDINATOR_DELEGATED,taskId:'',coordinatorConversationId:main,childTaskId:mode.endsWith('bad')?main:taskB}];
      const remaining=v.includeCoordinatorEvents?rows.filter(r=>r.sequence>v.afterSequence):[];
      const page=remaining.slice(0,v.limit);
      reply('researchProgressEventsPage',{scope,afterSequence:v.afterSequence,highWaterSequence:12n,discardedThrough:0n,historyGap:false,events:page,
        nextAfterSequence:remaining.length>page.length?page.at(-1)?.sequence:undefined,includeCoordinatorEvents:v.includeCoordinatorEvents});return;
    }
    if(!progressOpen||!mode.startsWith('progress-events')||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.scope.scheduleSha256!==scope.scheduleSha256||v.limit<1||v.limit>32||v.afterSequence>12n)process.exit(121);
    // Framed protocol-only synthetic peer; not real scheduler evidence.
    const todo='00000000-0000-4000-8000-000000000041';
    const events=[{sequence:11n,timeMs:1700000001000n,kind:ResearchProgressEventKind.TODO_STATUS,taskId:taskA,attemptId,todoId:todo,todoStatus:ResearchTodoStatus.RUNNING},
      {sequence:12n,timeMs:1700000002200n,kind:ResearchProgressEventKind.TODO_STATUS,taskId:taskA,attemptId,todoId:todo,todoStatus:ResearchTodoStatus.DONE}];
    const remaining=events.filter(e=>e.sequence>v.afterSequence),page=remaining.slice(0,v.limit);
    if(mode==='progress-events-malformed'&&page.length)Object.assign(page[0],{parentAttemptId:attemptId});
    const discarded=mode==='progress-events-gap'?10n:0n;
    reply('researchProgressEventsPage',{scope,afterSequence:v.afterSequence,highWaterSequence:12n,discardedThrough:discarded,historyGap:v.afterSequence<discarded,events:page,
      nextAfterSequence:remaining.length>page.length?page.at(-1)?.sequence:undefined});return;
  }
  if(method.case==='readTaskHistory'){
    const v=method.value;
    if(!archive||!progressOpen||!mode.startsWith('progress-task-history')||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.taskId!==taskB||v.attemptId!==attemptId||v.expectedClaimRevision!==2n)process.exit(125);
    const epoch=turn.sessionEpoch;
    const common={turnIndex:0,sessionEpoch:mode.endsWith('bad')?progressSession:epoch,turn:1n,projectGeneration:5n,profileName:'Actual profile',startedMs:times.startedMs,endedMs:times.endedMs,outcome:ResearchTurnOutcome.COMPLETED,messageComplete:true,byteOffset:0};
    const complete=mode.startsWith('progress-task-history-completion');
    const st=complete?{...turn.statistics,tools:{provider:{started:2n,completed:1n,failed:1n,denied:0n,unresolved:0n},native:{started:1n,completed:1n,failed:0n,denied:0n,unresolved:0n},rounds:1n,truncated:false}}:turn.statistics;
    const incoming='Synthetic visible task instruction';
    // For the completion projection force a legitimate full first page
    // (eight UTF-8 chunks), so continuation starts at assistant offset 0.
    const human=complete?Array.from({length:8},(_,i)=>({...common,origin:CoordinatorHistoryOrigin.HUMAN,text:i<7?incoming[i]!:incoming.slice(i),byteOffset:i,messageComplete:i===7})): [{...common,origin:CoordinatorHistoryOrigin.HUMAN,text:incoming}];
    const chunks=[...human,{...common,origin:CoordinatorHistoryOrigin.ASSISTANT,text:'Synthetic terminal reply',telemetry:{receiptId:turn.telemetryId,statistics:st}}];
    const start=v.cursor?human.length:0,page=chunks.slice(start,start+v.limit);
    const completion=complete&&(!v.cursor||mode.endsWith('replay'))?{toolName:'complete',taskId:mode.endsWith('foreign')?taskA:taskB,attemptId,claimRevision:2n,journalSequence:7n,committedMs:times.endedMs+10n,outcome:TaskCompletionOutcome.COMPLETED,report:'Synthetic terminal reply',checklist:[],dependencies:[],duplicateAssistantEpoch:epoch,duplicateAssistantTurn:1n,actualTiming:{sessionEpoch:epoch,turn:1n,callSha256:'a'.repeat(64),startedMs:times.startedMs+1n,endedMs:times.startedMs+11n,elapsedMs:10n,outcome:'returned'}}:undefined;
    reply('taskHistoryPage',{scope,taskId:taskB,attemptId,claimRevision:2n,availability:ResearchArchiveAvailability.AVAILABLE,totalTurns:1,sessionEpoch:epoch,
      chunks:page,next:start+page.length<chunks.length?{turnIndex:0,origin:CoordinatorHistoryOrigin.ASSISTANT,byteOffset:0}:undefined,completion});return;
  }
  if(method.case==='readResearchProgressPage'){
    const v=method.value;
    if(!progressOpen||v.progressSession!==progressSession||v.scope?.viewId!==scope.viewId||v.scope.scheduleSha256!==scope.scheduleSha256||!v.selection||v.limit!==32)process.exit(115);
    progressReads++;
    if(mode==='progress-stale'){reply('error',{code:-32031,message:'Stale progress view'});return;}
    const selection=v.selection.kind;
    let rows:any[];
    if(selection.case==='tasks')rows=taskRows;
    else if(selection.case==='todos')rows=todoRows.filter(t=>!selection.value.taskId||t.taskId===selection.value.taskId);
    else if(selection.case==='attempts')rows=attemptRows.filter(t=>t.taskId===selection.value.taskId);
    else process.exit(116);
    const offset=v.cursor?.nextOffset??0;
    const next=offset+1<rows.length?{viewId:mode==='progress-bad-cursor'?projectId:scope.viewId,selection:v.selection,nextOffset:offset+1}:undefined;
    reply('researchProgressPage',{scope:mode==='progress-mismatch'?{...scope,projectGeneration:6n}:scope,rows:{case:selection.case,value:{rows:rows.slice(offset,offset+1)}},total:rows.length,next});return;
  }
  if(method.case==='releaseResearchProgress'){
    if(!progressOpen||method.value.progressSession!==progressSession||method.value.scope?.viewId!==scope.viewId)process.exit(117);
    progressOpen=false;reply('completed',{});return;
  }
  if(method.case==='capabilities'){cap();return;}
  if(method.case==='getItem'){reply('itemDetail',{summary:fixedItem,editable:activeWriter?editable:undefined,manifestSha256:activeWriter?sha:''});return;}
  if(method.case==='inspectMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||v.ownerSession!==owner||!mode.startsWith('recovery')||mode==='recovery-legacy')process.exit(108);
    if(v.original){
      if(v.original.ownerSession!==owner||v.original.operationId!==v.operationId)process.exit(109);
      const original=create(ReviewMetadataMutationSchema,{...v.original,ownerSession:''});
      const exact=createHash('sha256').update('litshop-metadata-rpc-v1\0').update(toBinary(ReviewMetadataMutationSchema,original)).digest('hex');
      if(exact!==v.expectedReviewSha256)process.exit(109);
    }
    if(saved?.operationId===v.operationId){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.COMMITTED,action:RecoveryAction.NONE,stateSha256:'4'.repeat(64),existing:saved,currentItem:saved.item,currentManifestSha256:'2'.repeat(64),current:{title:saved.item.title}};
    }else if(mode==='recovery-nojournal'){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.NO_JOURNAL,action:RecoveryAction.NONE,stateSha256:'3'.repeat(64)};
    }else if(mode==='recovery-original'&&!v.original){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.PENDING,action:RecoveryAction.NONE,stateSha256:'3'.repeat(64),requiresOriginalProposal:true};
    }else{
      const after=v.original?.operation.case==='create'?v.original.operation.value.after:{title:'Native interrupted synthetic'};
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.PENDING,action:mode==='recovery-finalize'?RecoveryAction.FINALIZE_EDIT_RECEIPT:RecoveryAction.RESUME_CREATE,stateSha256:'3'.repeat(64),after,plannedItemId:fixedItem.id,nativeJournalSha256:'5'.repeat(64)};
    }
    reply('recoveryStatus',recoveryStatus);return;
  }
  if(method.case==='reviewMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||!recoveryStatus||!v.inspect||v.inspect.ownerSession!==owner||v.inspect.operationId!==recoveryStatus.operationId||v.inspect.expectedReviewSha256!==recoveryStatus.reviewSha256||v.expectedStateSha256!==recoveryStatus.stateSha256||recoveryStatus.action===RecoveryAction.NONE)process.exit(110);
    const status=mode==='recovery-tamper'?{...recoveryStatus,after:{title:'Unreviewed edit'}}:mode==='recovery-stale'?{...recoveryStatus,stateSha256:'9'.repeat(64)}:recoveryStatus;
    recoveryPending={status,recoveryId:'recover-'+id.toString()};reply('recoveryReview',recoveryPending);return;
  }
  if(method.case==='commitMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||!recoveryPending||v.ownerSession!==owner||v.recoveryId!==recoveryPending.recoveryId||v.stateSha256!==recoveryPending.status.stateSha256)process.exit(111);
    if(mode==='recovery-unknown')process.exit(0);
    saved={operationId:recoveryPending.status.operationId,reviewSha256:recoveryPending.status.reviewSha256,disposition:mode==='recovery-finalize'?MutationDisposition.ALREADY_COMMITTED:MutationDisposition.COMMITTED,item:{...fixedItem,title:recoveryPending.status.after.title,revision:8n}};
    if(mode!=='recovery-finalize')seq++;
    recoveryPending=undefined;
    const status={operationId:saved.operationId,reviewSha256:saved.reviewSha256,state:RecoveryState.COMMITTED,action:RecoveryAction.NONE,stateSha256:'4'.repeat(64),existing:saved,currentItem:saved.item,currentManifestSha256:'2'.repeat(64),current:{title:saved.item.title}};
    reply('recoveryOutcome',{status,receipt:saved});return;
  }
  if(method.case==='reviewMetadata'){
    if(!activeWriter||method.value.ownerSession!==owner)process.exit(96);
    const operation=method.value.operation;
    if(saved?.operationId===method.value.operationId){
      reply('mutationReview',{operationId:saved.operationId,reviewSha256:sha,existing:saved});return;
    }
    if(operation.case!=='create'&&operation.case!=='edit')process.exit(97);
    if(operation.case==='edit'&&(operation.value.itemId!==fixedItem.id||operation.value.expectedRevision!==7n||operation.value.expectedManifestSha256!==sha))process.exit(97);
    const after=mode==='wrong-review'?{...operation.value.after,title:'Altered review'}:operation.value.after;
    pending={operationId:method.value.operationId,reviewId:'review-'+id.toString(),reviewSha256:sha,after,...(operation.case==='edit'?{before:editable,itemId:fixedItem.id,expectedRevision:7n,expectedManifestSha256:sha}:{})};
    reply('mutationReview',pending);return;
  }
  if(method.case==='commitMetadata'){
    if(!activeWriter||!pending||method.value.ownerSession!==owner||method.value.reviewId!==pending.reviewId||method.value.reviewSha256!==sha)process.exit(98);
    if(mode==='unknown-commit')process.exit(0);
    saved={operationId:pending.operationId,disposition:MutationDisposition.COMMITTED,item:{...fixedItem,title:pending.after.title,revision:8n},reviewSha256:sha};
    seq++;pending=undefined;reply('mutationReceipt',saved);return;
  }
  if(method.case==='cancelReview'){
    if(!activeWriter||method.value.ownerSession!==owner)process.exit(99);
    if(recoveryPending?.recoveryId===method.value.reviewId)recoveryPending=undefined;
    else if(pending?.reviewId===method.value.reviewId)pending=undefined;
    else process.exit(99);
    reply('completed',{});return;
  }
  if(method.case==='revokeWriter'){
    if(method.value.ownerSession!==owner||!activeWriter)process.exit(100);
    activeWriter=false;pending=undefined;reply('completed',{});return;
  }
  if(method.case==='pollCommittedEvents'){
    if(!activeWriter||method.value.ownerSession!==owner||method.value.limit!==64)process.exit(101);
    const after=method.value.after;
    if(!after||after.epoch!==epoch){reply('committedEvents',{resetRequired:true,cursor:{epoch,sequence:seq},events:[]});return;}
    if(after.sequence===seq){reply('committedEvents',{cursor:{epoch,sequence:seq},events:[]});return;}
    reply('committedEvents',{cursor:{epoch,sequence:seq},events:[{sequence:mode==='event-gap'?seq+1n:seq,receipt:saved}]});return;
  }
  if(d.value.method.case==='listLibrary'||d.value.method.case==='searchLibrary'){
    reply('itemPage',{items:[{id:'00000000-0000-0000-0000-000000000001',title:'Synthetic item',revision:7n}]});return;
  }
  process.exit(95);
});
process.stdin.on('data',data=>decoder.feed(data));
process.stdin.on('end',()=>process.exit(0));
