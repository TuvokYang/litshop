/** Native host-only facade for the exact packaged research view. The renderer
 * receives the original canonical read presentation and can send only the
 * existing closed read intents; this file runs outside the renderer. It
 * never launches/owns a daemon, creates a scheduler, authorizes a write,
 * supplies a URL/path, or opens an arbitrary project from a renderer request.
 */
import type {ApplicationClient} from './rpc';
import {type ResearchSummary,ResearchEvidenceSelection} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {ResearchProgressModel} from './research_progress_model';
import {SharedResearchBridge,type MainHostMessage,type HandoffNavigationResult} from './shared_research_bridge';
import {readCoordinatorSnapshot} from './coordinator_progress_model';
import {readCoordinatorHistorySnapshot,readTaskHistorySnapshot} from './coordinator_history_model';
import {readHandoffSnapshot,readHandoffDetailSnapshot,projectSignalRoute} from './handoff_history_model';
import {metadataUuid,metadataRevision,type HostMessage,type ResearchSnapshot} from '../../../ui/webview/src/contracts';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import type {TaskCardDetailReply} from '../../../ui/webview/src/task-card-details';
import type {EvidenceResponse} from '../../../ui/webview/src/evidence-client';
import type {HandoffQuery,HandoffNavigation,HandoffDetailQuery,HandoffRow} from '../../../ui/webview/src/handoff-presentation';
import {decodeBoardEventBatch,type BoardEvent,type BoardEventBatch,type BoardSignal} from '../../../ui/webview/src/research-board-events';

/** Narrow host-side port: the actual application client supplies all exact
 * held-view/cursor/response validation. Even its write/launch methods are
 * absent here. Native owner IPC and a mutable RPC dispatcher are NOT inputs.
 */
export type NativeResearchReadPort=Pick<ApplicationClient,
 'isClosed'|'canReadProgress'|'openResearchProgress'|'readResearchProgress'|'releaseResearchProgress'|
 'canReadCoordinatorProgress'|'readCoordinatorProgress'|'canReadCoordinatorHistory'|'readCoordinatorHistory'|
 'canReadTaskHistory'|'readTaskHistory'|'canReadHandoffHistory'|'readHandoffHistory'|
 'canReadResearchEvidence'|'readResearchEvidence'|'canReadProgressEvents'|'canReadCoordinatorEvents'|'readResearchProgressEvents'|
 'canReadBoardSignals'|'readBoardSignals'>;
export type NativeResearchReadMessage=HostMessage|MainHostMessage|TaskCardDetailReply|EvidenceResponse;
export type NativeResearchReadFailure='unavailable'|'stale';
export interface NativeResearchReadSink{
 post(message:NativeResearchReadMessage):void;
 unavailable?(failure:NativeResearchReadFailure):void;
}
/** Native holder-only policy. Not a renderer message or a permission token.
 * Board events have a separate trusted host read below, not a new generic
 * IPC dispatch. Every mutation/composer/capability is deliberately absent.
 */
export const nativeResearchUnsupported=Object.freeze([
 'start','submit','stop','queue','attach','voice','choose','policy','answer_permission','execute','edit','delete','external','network',
 'role_write','workspace_write','native_actor_control',
] as const);

type Selection={client:NativeResearchReadPort;projectId:string;generation:bigint};
type CurrentGuard={selection:Selection;epoch:number};
type EventWatermark={selection:Selection;sequence:string;coordinator:boolean;signals:boolean};

export class NativeResearchReadFacade{
 private readonly model=new ResearchProgressModel();
 private readonly bridge:SharedResearchBridge;
 private selection?:Selection;
 private epoch=0;
 private accepting=false;
 private ready=false;
 private closed=false;
 private serial:Promise<unknown>=Promise.resolve();
 private eventWatermark?:EventWatermark;
 private presentation?:'board'|'task'|'coordinator';
 constructor(private readonly sink:NativeResearchReadSink){
  const post=(m:NativeResearchReadMessage)=>{
   if(this.closed)return;
   if(m.type==='research.clear')this.presentation=undefined;
   else if(m.type==='research.snapshot')this.presentation=m.snapshot.progress?.selection==='project'?'board':'task';
   else if(m.type==='research.coordinator.snapshot')this.presentation='coordinator';
   this.sink.post(m);
  };
  // These are the same canonical read messages and decoder used by the VS
  // Code shared view. Never attach NativeResearchBridge's mutable lane.
  this.bridge=new SharedResearchBridge(post,
   q=>{void this.selectTask(q)},
   q=>this.readCurrent(async (g)=>{const result=await this.model.inspectTaskCard(q);return this.current(g)?result:undefined}),post,
   q=>this.readCurrent(async g=>{
    const held=this.model.reviewedBoardProject(q.projectId,q.viewRevision);
    if(!held||!g.selection.client.canReadCoordinatorProgress)return;
    const main=await readCoordinatorSnapshot(g.selection.client,held.header,q.viewRevision);
    if(!this.held(g,held.snapshot)||main.main?.conversationId!==q.conversationId||main.main.revision!==q.mainRevision)return;
    const history=g.selection.client.canReadCoordinatorHistory?await readCoordinatorHistorySnapshot(g.selection.client,held.header,main):undefined;
    if(!this.held(g,held.snapshot))return;
    const handoffs=await this.readHandoffs(g,{projectId:main.projectId,generation:main.generation,viewRevision:main.viewRevision,
     participant:{kind:'coordinator',id:main.main.conversationId}},main);
    if(this.held(g,held.snapshot))return {snapshot:main,history,handoffs};
   }),post,
   (q,row)=>this.readCurrent(g=>this.handoffDetail(g,q,row)),
   q=>this.readCurrent(g=>this.navigateHandoff(g,q)),
   q=>this.readCurrent(async g=>{
    const held=this.model.reviewedBoardProject(q.projectId,q.viewRevision),client=g.selection.client;
    if(!held||!client.canReadResearchEvidence||held.header.scope?.projectGeneration.toString()!==q.generation)return;
    const page=await client.readResearchEvidence(held.header,q.selection==='references'?ResearchEvidenceSelection.REFERENCES:ResearchEvidenceSelection.CLAIMS,q.offset);
    return this.held(g,held.snapshot)?page:undefined;
   }),post);
 }
 private guard():CurrentGuard|undefined{
  return !this.closed&&this.selection&&!this.selection.client.isClosed?{selection:this.selection,epoch:this.epoch}:undefined;
 }
 private current(g:CurrentGuard){return !this.closed&&this.selection===g.selection&&g.epoch===this.epoch&&!g.selection.client.isClosed}
 private held(g:CurrentGuard,snapshot:ResearchSnapshot){
  return this.current(g)&&this.model.snapshot===snapshot&&snapshot.projectId===g.selection.projectId&&snapshot.progress?.projectGeneration===g.selection.generation.toString();
 }
 private enqueue<T>(fn:()=>Promise<T>):Promise<T>{
  const p=this.serial.then(fn);this.serial=p.catch(()=>undefined);return p;
 }
 private readCurrent<T>(fn:(g:CurrentGuard)=>Promise<T|undefined>):Promise<T|undefined>{
  const g=this.guard();
  if(!g||!this.accepting)return Promise.resolve(undefined);
  return this.enqueue(async()=>{
   if(!this.current(g)||!this.accepting)return;
   try{const value=await fn(g);return this.current(g)?value:undefined}
   catch{
    if(!this.closed&&this.selection===g.selection&&this.epoch===g.epoch){
     this.invalidate(g.selection.client.isClosed?'unavailable':'stale');
     await this.model.clear().catch(()=>undefined);
    }
    return undefined;
   }
  });
 }
 private invalidate(failure?:NativeResearchReadFailure){
  ++this.epoch;this.accepting=false;this.selection=undefined;this.eventWatermark=undefined;this.bridge.clear();
  if(failure&&!this.closed)this.sink.unavailable?.(failure);
 }
 /** Called ONLY by trusted native project selection, with an actual summary
  * from that client's reviewed research list. It is not part of receive().
  * The application protocol independently verifies exact project generation
  * and bound physical roots; a changed view is not reopened automatically.
  */
 async selectReviewedProject(client:NativeResearchReadPort,project:ResearchSummary):Promise<boolean>{
  if(this.closed||client.isClosed||!client.canReadProgress||!metadataUuid(project.id)||typeof project.generation!=='bigint'||!metadataRevision(project.generation.toString()))return false;
  const copy=structuredClone(project),selection={client,projectId:copy.id,generation:copy.generation};
  const g={selection,epoch:++this.epoch};this.selection=selection;this.accepting=false;this.eventWatermark=undefined;this.bridge.clear();
  return this.enqueue(async()=>{
   if(!this.current(g))return false;
   try{
    const snapshot=await this.model.selectProject(client,copy);
    if(!snapshot||!this.held(g,snapshot)||snapshot.progress?.selection!=='project')return false;
    let main:CoordinatorSnapshot|undefined;
    if(client.canReadCoordinatorProgress){
     const held=this.model.reviewedBoardProject(snapshot.projectId,snapshot.revision);
     if(held){
      main=await readCoordinatorSnapshot(client,held.header,snapshot.revision);
     }
    }
    if(!this.held(g,snapshot))return false;
    this.accepting=true;
    if(!this.bridge.publish(snapshot))throw Error('Invalid canonical board presentation');
    if(main?.main&&!this.bridge.offerMain(main))throw Error('Invalid canonical Coordinator offer');
    return true;
   }catch{
    if(this.current(g)){this.invalidate('stale');await this.model.clear().catch(()=>undefined)}
    return false;
   }
  });
 }
 /** Renderer IPC accepts only the original read-only message grammar. No
  * paths, transport, client choice, project creation, raw RPC or approvals.
  * Native host attaches a fresh facade for each renderer/document lifetime.
  */
 receive(raw:unknown):boolean{
  if(this.closed)return false;
  if(!this.ready){
   if(!raw||typeof raw!=='object'||Array.isArray(raw))return false;
   const v=raw as Record<string,unknown>;
   if(Object.keys(v).sort().join('|')!=='type|version'||v.version!==1||v.type!=='research.ready')return false;
   this.ready=this.bridge.receive(raw);return this.ready;
  }
  const g=this.guard();
  return !!g&&this.accepting&&this.bridge.receive(raw);
 }
 private async selectTask(q:{projectId:string;expectedRevision:number;taskId:string}){
  const g=this.guard();if(!g||!this.accepting)return;
  this.accepting=false;
  return this.enqueue(async()=>{
   if(!this.current(g))return;
   try{
    const snapshot=await this.model.selectTask(q.projectId,q.expectedRevision,q.taskId);
    if(!snapshot||!this.held(g,snapshot))return;
    const records=await this.taskRecords(g,snapshot);
    if(this.held(g,snapshot)){
     this.accepting=true;
     if(!this.bridge.publish(snapshot))throw Error('Invalid canonical task presentation');
     if(records.taskHistory)this.bridge.publishTaskHistory(records.taskHistory);
     if(records.handoffs)this.bridge.publishHandoffHistory(records.handoffs);
    }
   }catch{
    if(this.current(g)){this.invalidate('stale');await this.model.clear().catch(()=>undefined)}
   }
  });
 }
 private base(q:HandoffDetailQuery):HandoffQuery{
  return {projectId:q.projectId,generation:q.generation,viewRevision:q.viewRevision,participant:q.participant};
 }
 private async readHandoffs(g:CurrentGuard,q:HandoffQuery,knownMain?:CoordinatorSnapshot){
  const client=g.selection.client,held=this.model.reviewedHandoffScope(q);
  if(!held||!client.canReadHandoffHistory||!this.held(g,held.snapshot))return;
  try{
   const main=knownMain??(client.canReadCoordinatorProgress?await readCoordinatorSnapshot(client,held.header,q.viewRevision):undefined);
   if(!this.held(g,held.snapshot))return;
   const history=await readHandoffSnapshot(client,held.header,q,held.tasks,main);
   return this.held(g,held.snapshot)?history:undefined;
  }catch{return undefined}
 }
 private async handoffDetail(g:CurrentGuard,q:HandoffDetailQuery,row:HandoffRow){
  const client=g.selection.client,held=this.model.reviewedHandoffScope(this.base(q));
  if(!held||!client.canReadHandoffHistory||!this.held(g,held.snapshot))return;
  const detail=await readHandoffDetailSnapshot(client,held.header,q,row);
  return this.held(g,held.snapshot)?detail:undefined;
 }
 private async taskRecords(g:CurrentGuard,snapshot:ResearchSnapshot){
  const p=snapshot.progress,client=g.selection.client;
  if(p?.selection!=='task'||!p.projectGeneration||!this.held(g,snapshot))return {};
  const attempt=p.lastAttemptId,held=attempt?this.model.reviewedTaskHistory(snapshot.projectId,p.projectGeneration,snapshot.revision,snapshot.taskId,attempt):undefined;
  let taskHistory;
  try{if(client.canReadTaskHistory&&attempt&&held)taskHistory=await readTaskHistorySnapshot(client,held.header,snapshot.taskId,attempt,held.claimRevision,snapshot.revision)}catch{/* no inferred history */}
  if(!this.held(g,snapshot))return {};
  const handoffs=await this.readHandoffs(g,{projectId:snapshot.projectId,generation:p.projectGeneration,viewRevision:snapshot.revision,participant:{kind:'task',id:snapshot.taskId}});
  return this.held(g,snapshot)?{taskHistory,handoffs}:{};
 }
 private async navigateHandoff(g:CurrentGuard,q:HandoffNavigation):Promise<HandoffNavigationResult|undefined>{
  const client=g.selection.client,base=this.base(q),held=this.model.reviewedHandoffScope(base);
  if(!held||!client.canReadHandoffHistory||!this.held(g,held.snapshot))return;
  if(q.target.kind==='task'){
   const task=await this.model.selectHandoffTask(base,q.target.id);
   if(!task||!this.held(g,task))return;
   const records=await this.taskRecords(g,task);
   if(this.held(g,task))return {task,...records};
  }else if(client.canReadCoordinatorProgress){
   const main=await readCoordinatorSnapshot(client,held.header,q.viewRevision);
   if(!this.held(g,held.snapshot)||main.main?.conversationId!==q.target.id)return;
   const board=this.model.boardForHandoffCoordinator(base);
   if(!board||!this.held(g,board))return;
   const history=client.canReadCoordinatorHistory?await readCoordinatorHistorySnapshot(client,held.header,main):undefined;
   if(!this.held(g,board))return;
   const handoffs=await this.readHandoffs(g,{...base,participant:{kind:'coordinator',id:q.target.id}},main);
   if(this.held(g,board))return {main:{snapshot:main,history,handoffs}};
  }
 }
 /** Trusted host-only read of the exact currently held board's structural
  * event suffix. No arbitrary cursor or selection from renderer IPC. Full
  * bounded batch is validated before consuming the watermark; no stream/
  * model work is synthesized and no automatic refresh/reopen occurs.
  */
 readBoardEvents():Promise<BoardEventBatch|undefined>{
  return this.readCurrent(async g=>{
   const snapshot=this.model.snapshot,client=g.selection.client;
   if(this.presentation!=='board'||!snapshot||!this.held(g,snapshot)||snapshot.progress?.selection!=='project'||!client.canReadProgressEvents)return;
   const held=this.model.reviewedBoardProject(snapshot.projectId,snapshot.revision),scope=held?.header.scope;
   if(!held||!scope)return;
   const coordinator=client.canReadCoordinatorEvents,signals=client.canReadBoardSignals;
   const prior=this.eventWatermark;
   if(prior&&(prior.selection!==g.selection||prior.coordinator!==coordinator||prior.signals!==signals))return;
   const after=prior?.sequence??'0',initial=BigInt(after),high=scope.scheduleRevision??0n;
   if(initial>high)return;
   const events:BoardEvent[]=[],routes:BoardSignal[]=[];
   let cursor=initial,discarded:bigint|undefined,gap=false,ended=false;
   for(let i=0;i<128;i++){
    if(!this.held(g,snapshot))return;
    const page=await client.readResearchProgressEvents(held.header,cursor,undefined,coordinator);
    if(page.includeCoordinatorEvents!==coordinator||page.highWaterSequence!==high||page.afterSequence!==cursor||discarded!==undefined&&discarded!==page.discardedThrough)return;
    if(discarded===undefined){discarded=page.discardedThrough;gap=page.historyGap}
    for(const e of page.events){
     const timeMs=Number(e.timeMs);if(!Number.isSafeInteger(timeMs)||timeMs<=0||events.length>=4096)return;
     events.push({sequence:e.sequence.toString(),timeMs,kind:e.kind,taskId:e.taskId,
      ...(e.attemptId?{attemptId:e.attemptId}:{}),...(e.parentTaskId?{parentTaskId:e.parentTaskId}:{}),...(e.parentAttemptId?{parentAttemptId:e.parentAttemptId}:{}),
      ...(e.todoId?{todoId:e.todoId}:{}),...(e.taskStatus!==undefined?{taskStatus:e.taskStatus}:{}),...(e.todoStatus!==undefined?{todoStatus:e.todoStatus}:{}),
      ...(e.coordinatorConversationId?{coordinatorConversationId:e.coordinatorConversationId}:{}),...(e.childTaskId?{childTaskId:e.childTaskId}:{}),
      ...(e.coordinatorOwner!==undefined?{coordinatorOwner:e.coordinatorOwner}:{})});
    }
    if(page.nextAfterSequence===undefined){ended=true;break}
    if(page.nextAfterSequence<=cursor||page.nextAfterSequence>high)return;
    cursor=page.nextAfterSequence;
   }
   if(!ended||discarded===undefined||!this.held(g,snapshot))return;
   if(signals){
    let cursor=initial,complete=false;
    for(let i=0;i<128;i++){
     if(!this.held(g,snapshot))return;
     const page=await client.readBoardSignals(held.header,cursor);
     if(page.afterSequence!==cursor||page.highWaterSequence!==high)return;
     for(const row of page.rows){
      const a=row.source,b=row.target,route=projectSignalRoute(row),timeMs=Number(row.createdMs);
      if(!a||!b||!a.attemptId||!route||!Number.isSafeInteger(timeMs)||routes.length+events.length>=4096)return;
      routes.push({eventId:row.eventId,sequence:row.sequence.toString(),generation:row.projectGeneration.toString(),timeMs,
       sourceTaskId:a.participantId,sourceTaskRevision:a.revision.toString(),sourceAttemptId:a.attemptId,targetTaskId:b.participantId,
       targetTaskRevision:b.revision.toString(),...(row.receiveAttemptId?{receiveAttemptId:row.receiveAttemptId}:{}),summary:row.summary,route});
     }
     if(page.nextAfterSequence===undefined){complete=true;break}
     if(page.nextAfterSequence<=cursor||page.nextAfterSequence>high)return;
     cursor=page.nextAfterSequence;
    }
    if(!complete)return;
   }
   const batch=decodeBoardEventBatch({projectId:snapshot.projectId,generation:g.selection.generation.toString(),revision:snapshot.revision,
    afterSequence:after,highWaterSequence:high.toString(),discardedThrough:discarded.toString(),historyGap:gap,events,
    ...(coordinator?{includesCoordinator:true as const}:{}),...(signals?{signals:routes}:{})});
   if(!batch||!this.held(g,snapshot)||Buffer.byteLength(JSON.stringify(batch))>2*1024*1024)return;
   this.eventWatermark={selection:g.selection,sequence:batch.highWaterSequence,coordinator,signals};
   return batch;
  });
 }
 /** Native host teardown. Read lease release is serialized behind in-flight
  * reads; the borrowed application's RPC client/owner process is never
  * disposed or opened by this facade.
  */
 clear():Promise<void>{
  if(this.closed)return Promise.resolve();
  this.invalidate();return this.enqueue(()=>this.model.clear());
 }
 dispose():Promise<void>{
  if(!this.closed){this.invalidate();this.closed=true;this.bridge.dispose()}
  return this.enqueue(()=>this.model.clear());
 }
 /** Host test/close helper: wait for owned read traffic, not provider work. */
 settled():Promise<void>{return this.serial.then(()=>undefined)}
}
