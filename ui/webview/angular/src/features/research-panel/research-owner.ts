import {DestroyRef,Injectable,InjectionToken,computed,inject,signal} from '@angular/core';
import {decodeHostMessage,visibleArtifactActions,type Command,type CommandEnvelope,type ResearchSnapshot} from '../../../../src/contracts.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import {decodeTaskHistory,decodeCoordinatorHistory,type TaskHistorySnapshot,type CoordinatorHistorySnapshot} from '../../../../src/coordinator-history-presentation.js';
import {HandoffEvidenceStore,type HandoffEvidenceIntent} from '../handoff-evidence';
import {decodeHandoffHistory,sameHandoffQuery} from '../../../../src/handoff-presentation.js';
import {TaskCardDetailClient} from '../../../../src/task-card-client.js';
import {decodeTaskCardDetailQuery,type TaskCardDetailRequest,type TaskCardDetailQuery} from '../../../../src/task-card-details.js';
import {projectBoardProjection} from '../../../../src/board-projection.js';
import type {BoardSelection} from '../research-board/research-graph-store';
import {canComposeCommand} from '../research-composer/composer-store';

export type CoordinatorSelection={version:1;type:'research.coordinator.select';projectId:string;viewRevision:number;conversationId:string;mainRevision:string};
export type ResearchOwnerIntent=CommandEnvelope|CoordinatorSelection|HandoffEvidenceIntent|TaskCardDetailRequest|{version:1;type:'research.ready'};
export interface ResearchOwnerPort {
  send(intent:ResearchOwnerIntent):void|boolean;
  subscribe?(receiver:(message:unknown)=>void):()=>void;
}
export const RESEARCH_OWNER_PORT=new InjectionToken<ResearchOwnerPort>('Litshop research owner port');
export interface ResearchOwnerScope{
  readonly epoch:number;readonly projectId:string;readonly generation:string|null;readonly taskId:string;readonly revision:number;
  readonly snapshot:ResearchSnapshot|null;readonly coordinator:CoordinatorSnapshot|null;
  readonly history:TaskHistorySnapshot|CoordinatorHistorySnapshot|null;readonly offer:CoordinatorSnapshot|null;
}
const record=(raw:unknown):raw is Record<string,unknown>=>!!raw&&typeof raw==='object'&&!Array.isArray(raw);
const only=(r:Record<string,unknown>,keys:readonly string[])=>Object.keys(r).every(k=>keys.includes(k));
const id=(s:unknown):s is string=>typeof s==='string'&&/^[A-Za-z0-9_.:-]{1,128}$/.test(s);
const scopeKey=(projectId:string,taskId:string,generation:string|null)=>JSON.stringify([projectId,taskId,generation]);
const gen=(s:ResearchSnapshot)=>s.progress?.projectGeneration??null;
const equalFile=(a:ResearchSnapshot['attachments'][number],b:ResearchSnapshot['attachments'][number])=>a.workspaceId===b.workspaceId&&a.generation===b.generation&&a.relativePath===b.relativePath&&a.sha256===b.sha256;
function projectCommand(snapshot:ResearchSnapshot,command:Command):Command|undefined{
  if(command.kind==='select_task'){
    if(snapshot.progress?.selection!=='project'||snapshot.progress.canSelectTask!==true||!snapshot.progress.tasks?.some(t=>t.id===command.taskId))return;
    return {kind:'select_task',taskId:command.taskId};
  }
  if(command.kind==='open_artifact'){
    const authoritative=[...(snapshot.artifacts??[]),...snapshot.messages.flatMap(m=>m.artifacts??[])].find(a=>JSON.stringify(a)===JSON.stringify(command.artifact));
    if(!authoritative||!visibleArtifactActions(snapshot,authoritative).includes(command.mode))return;
    return {kind:'open_artifact',artifact:authoritative,mode:command.mode};
  }
  if(!canComposeCommand(snapshot,command))return;
  switch(command.kind){
    case 'submit':return {kind:'submit',text:command.text,...(command.when!==undefined?{when:command.when}:{})};
    case 'stop':return {kind:'stop'};
    case 'pick_attachment':return {kind:'pick_attachment'};
    case 'voice_input':return {kind:'voice_input'};
    case 'add_context':return {kind:'add_context',id:command.id};
    case 'remove_context':return {kind:'remove_context',id:command.id};
    case 'remove_queue':return {kind:'remove_queue',entryId:command.entryId};
    case 'remove_attachment':{const file=snapshot.attachments.find(f=>equalFile(f,command.file));return file?{kind:'remove_attachment',file}:undefined;}
    case 'choose':return {kind:'choose',field:command.field,id:command.id};
    case 'set_mode':return {kind:'set_mode',mode:command.mode};
    case 'set_policy':return (command.scope==='inside'||command.scope==='outside')&&typeof command.enabled==='boolean'?{kind:'set_policy',operation:command.operation,scope:command.scope,enabled:command.enabled}:undefined;
    case 'answer_permission':return {kind:'answer_permission',requestId:command.requestId,optionId:command.optionId};
    default:return undefined;
  }
}
@Injectable()
export class ResearchPanelOwner {
 private readonly port=inject(RESEARCH_OWNER_PORT,{optional:true});
 private readonly destroyRef=inject(DestroyRef);
 private readonly handoff=inject(HandoffEvidenceStore,{optional:true});
 private readonly state=signal<ResearchOwnerScope|null>(null);
 private readonly connectedState=signal(!!this.port);
 private readonly cardDetails=new TaskCardDetailClient(request=>{if(!this.port||this.destroyed||this.port.send(request)===false)throw Error('Task card owner unavailable');});
 readonly detailLoader=(query:TaskCardDetailQuery,signal:AbortSignal)=>{
  const q=decodeTaskCardDetailQuery(query),board=this.board(),task=q&&board?.nodes.find(n=>n.task?.id===q.taskId)?.task;
  if(!q||!board||!task||q.projectId!==board.projectId||q.generation!==board.generation||q.revision!==board.revision||q.taskRevision!==task.taskRevision)return Promise.resolve(undefined);
  return this.cardDetails.load(q,signal);
 };
 readonly board=computed(()=>{
  const current=this.state(),s=current?.snapshot,p=s?.progress;
  if(!s||p?.selection!=='project'||!p.projectGeneration||!p.projectTitle)return undefined;
  return projectBoardProjection({id:s.projectId,generation:p.projectGeneration,name:p.projectTitle},s,current?.offer??undefined);
 });
 readonly connected=this.connectedState.asReadonly();
 readonly scopes=computed(()=>{const current=this.state();return current?[current]:[];});
 private epoch=0;private sequence=0;private started=false;private destroyed=false;
 private currentOfferRequested?:CoordinatorSelection;
 private readonly submissionReceipts=new Map<string,{epoch:number,localId:string}>();
 private readonly localSequences=new Map<string,number>();
 constructor(){this.destroyRef.onDestroy(()=>{this.destroyed=true;this.reset();this.connectedState.set(false);});}
 start():void{
   if(this.started||this.destroyed||!this.port)return;this.started=true;
   const unsubscribe=this.port.subscribe?.(message=>this.receive(message));
   if(unsubscribe)this.destroyRef.onDestroy(unsubscribe);
   try{if(this.port.send({version:1,type:'research.ready'})===false)this.connectedState.set(false);}catch{this.connectedState.set(false);}
 }
 private reset(){this.cardDetails.cancel();this.handoff?.clear();this.epoch++;this.state.set(null);this.submissionReceipts.clear();this.localSequences.clear();this.currentOfferRequested=undefined;}
 private replace(scope:Omit<ResearchOwnerScope,'epoch'>):void{
   this.cardDetails.cancel();this.epoch++;this.submissionReceipts.clear();this.localSequences.clear();this.currentOfferRequested=undefined;
   this.state.set({...scope,epoch:this.epoch});
 }
 receive(value:unknown):boolean{
   if(this.destroyed||!record(value)||value.version!==1)return false;
   // Clone direct embedding-call messages just like the browser's structured
   // postMessage delivery; later mutations by the caller cannot rewrite the view.
   let raw:Record<string,unknown>;
   try{raw=structuredClone(value);}catch{return false;}
   if(this.cardDetails.receive(raw))return true;
   if(raw.type==='research.clear'){
     if(!only(raw,['version','type']))return false;this.reset();return true;
   }
   if(raw.type==='research.snapshot'){
     if(!only(raw,['version','type','snapshot']))return false;
     const m=decodeHostMessage(raw);if(!m||m.type!=='research.snapshot')return false;
     let s=m.snapshot;const old=this.state(),nextGen=gen(s);
     if(old&&old.projectId===s.projectId&&old.generation!==null&&(nextGen===null||BigInt(nextGen)<BigInt(old.generation)))return false;
     const same=!!old&&!!old.snapshot&&scopeKey(old.projectId,old.taskId,old.generation)===scopeKey(s.projectId,s.taskId,nextGen);
     if(same&&old&&s.revision<=old.revision)return false;
     const result=s.submissionResult;
     if(result){
       const binding=same&&old?this.submissionReceipts.get(result.requestId):undefined;
       // A receipt belongs to the one exact issued epoch. Do not translate
       // unknown/old receipts into an Angular-local request ID.
       const {submissionResult:_unmapped,...rest}=s;
       s=binding&&old&&binding.epoch===old.epoch?{...rest,submissionResult:{requestId:binding.localId,accepted:result.accepted}}:rest;
       if(binding)this.submissionReceipts.delete(result.requestId);
     }
     const scope={projectId:s.projectId,taskId:s.taskId,generation:nextGen,revision:s.revision,snapshot:s,coordinator:null,history:null,offer:null};
     if(same&&old){this.cardDetails.cancel();this.currentOfferRequested=undefined;this.state.set({...scope,epoch:old.epoch});}else this.replace(scope);
     this.handoff?.bindSnapshot(s);
     return true;
   }
   if(raw.type==='research.coordinator.offer'){
     if(!only(raw,['version','type','snapshot']))return false;
     const c=decodeCoordinatorSnapshot(raw.snapshot),old=this.state(),s=old?.snapshot;
     if(!c?.main||!old||!s||s.progress?.selection!=='project'||c.projectId!==old.projectId||c.generation!==old.generation||c.viewRevision!==old.revision)return false;
     this.currentOfferRequested=undefined;this.state.set({...old,offer:c});return true;
   }
   if(raw.type==='research.coordinator.snapshot'){
     if(!only(raw,['version','type','snapshot','history','handoffs']))return false;
     const c=decodeCoordinatorSnapshot(raw.snapshot);if(!c?.main)return false;
     const m=c.main,history=raw.history===undefined?null:decodeCoordinatorHistory(raw.history);
     const handoffs=raw.handoffs===undefined?undefined:decodeHandoffHistory(raw.handoffs);
     if(raw.handoffs!==undefined&&(!handoffs||!sameHandoffQuery(handoffs,{projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,participant:{kind:'coordinator',id:m.conversationId}})))return false;
     if(raw.history!==undefined&&(!history||history.projectId!==c.projectId||history.generation!==c.generation||history.viewRevision!==c.viewRevision||history.conversationId!==m.conversationId||history.mainRevision!==m.revision))return false;
     const old=this.state();
     if(old){
       if(old.projectId!==c.projectId||old.generation!==c.generation||c.viewRevision<old.revision)return false;
       if(old.snapshot){
         const selection=this.currentOfferRequested;
         if((!selection||selection.projectId!==c.projectId||selection.conversationId!==m.conversationId||selection.viewRevision!==c.viewRevision||selection.mainRevision!==m.revision)&&!this.handoff?.admitCoordinatorNavigation(c))return false;
       }else{
         const prior=old.coordinator?.main;
         if(prior?.conversationId!==m.conversationId){if(!this.handoff?.admitCoordinatorNavigation(c))return false;}
         else if(BigInt(m.revision)<BigInt(prior.revision))return false;
       }
     }
     const scope={projectId:c.projectId,taskId:m.conversationId,generation:c.generation,revision:c.viewRevision,snapshot:null,coordinator:c,history:history??null,offer:null};
     if(old&&!old.snapshot&&old.coordinator?.main?.conversationId===m.conversationId){this.state.set({...scope,epoch:old.epoch});}else this.replace(scope);
     this.handoff?.bindCoordinator(c,old?.snapshot?.locale??'zh-CN');
     if(handoffs)this.handoff?.receive({version:1,type:'research.handoff-history.snapshot',history:handoffs});
     return true;
   }
   if(raw.type==='research.task-history.snapshot'){
     if(!only(raw,['version','type','history']))return false;
     const h=decodeTaskHistory(raw.history),old=this.state(),s=old?.snapshot,p=s?.progress;
     if(!h||!old||!s||p?.selection!=='task'||h.projectId!==old.projectId||h.taskId!==old.taskId||h.generation!==old.generation||h.viewRevision!==old.revision||h.attemptId!==p.lastAttemptId||!p.attempts?.some(a=>a.id===h.attemptId))return false;
     this.state.set({...old,history:h});return true;
   }
   return this.handoff?.receive(raw)??false;
 }
 selectBoard(epoch:number,selection:BoardSelection):boolean{
   const current=this.state(),board=this.board();if(!current||!board||current.epoch!==epoch)return false;
   if(selection.kind==='coordinator')return board.coordinatorId==='coordinator:'+selection.id&&this.selectCoordinator(epoch,board.revision);
   if(!board.canSelectTask||!board.nodes.some(node=>node.task?.id===selection.id))return false;
   const intent:CommandEnvelope={version:1,type:'research.intent',projectId:board.projectId,taskId:board.projectId,expectedRevision:board.revision,requestId:'board-'+(++this.boardSequence),command:{kind:'select_task',taskId:selection.id}};
   return this.dispatch(epoch,intent);
 }
 private boardSequence=0;
 selectCoordinator(epoch:number,expectedRevision:number):boolean{
   const c=this.state(),offer=c?.offer,main=offer?.main;
   if(!this.port||!c||!offer||!main||this.destroyed||c.epoch!==epoch||expectedRevision!==c.revision||offer.viewRevision!==c.revision||offer.generation!==c.generation||offer.projectId!==c.projectId||this.currentOfferRequested)return false;
   const selection:CoordinatorSelection={version:1,type:'research.coordinator.select',projectId:c.projectId,viewRevision:c.revision,conversationId:main.conversationId,mainRevision:main.revision};
   this.currentOfferRequested=selection;
   try{if(this.port.send(selection)===false){this.currentOfferRequested=undefined;return false;}return true;}catch{return false;}
 }
 dispatch(epoch:number,intent:CommandEnvelope):boolean{
   const c=this.state(),s=c?.snapshot,port=this.port;
   if(this.destroyed||!this.connectedState()||!port||!s||!c||epoch!==c.epoch||intent.version!==1||intent.type!=='research.intent'||intent.projectId!==c.projectId||intent.taskId!==c.taskId||intent.expectedRevision!==c.revision||!id(intent.requestId)||!record(intent.command))return false;
   const parsed=/^([A-Za-z0-9_.:-]{1,108})-([1-9][0-9]{0,15})$/.exec(intent.requestId);
   if(!parsed)return false;
   const prefix=parsed[1]!,local=Number(parsed[2]),prior=this.localSequences.get(prefix);
   if(!Number.isSafeInteger(local)||(prior!==undefined&&local<=prior)||(prior===undefined&&this.localSequences.size>=32))return false;
   let command:Command|undefined;try{command=projectCommand(s,intent.command);}catch{return false;}
   if(!command)return false;
   // Maintain the shared VS Code host's canonical monotonic request
   // sequence, independent of two component-local request ID generators.
   if(this.sequence>=Number.MAX_SAFE_INTEGER)return false;
   const requestId='webview-'+(++this.sequence);
   this.localSequences.set(prefix,local);
   if(command.kind==='submit'){
     // Bound indeterminate deliveries. A filled ledger rejects new submits
     // instead of forgetting a pending receipt and accidentally retransmitting.
     if(this.submissionReceipts.size>=128)return false;
     this.submissionReceipts.set(requestId,{epoch,localId:intent.requestId});
   }
   const envelope:CommandEnvelope={version:1,type:'research.intent',projectId:c.projectId,taskId:c.taskId,expectedRevision:c.revision,requestId,command};
   if(port.send(envelope)===false){this.submissionReceipts.delete(requestId);return false;}
   return true;
 }
}
