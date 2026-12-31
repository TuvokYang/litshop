import {decodeEvidenceQuery,decodeEvidencePage,type EvidenceQuery,type EvidencePage} from '../../../ui/webview/src/research-evidence-presentation';
import type {EvidenceResponse} from '../../../ui/webview/src/evidence-client';
import {decodeHostMessage,type HostMessage,type ResearchSnapshot} from '../../../ui/webview/src/contracts';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeCoordinatorHistory,decodeTaskHistory,type CoordinatorHistorySnapshot,type TaskHistorySnapshot} from '../../../ui/webview/src/coordinator-history-presentation';
import {decodeTaskCardDetailRequest,decodeTaskCardDetail,type TaskCardDetailReply,type TaskCardDetailQuery,type TaskCardDetail} from '../../../ui/webview/src/task-card-details';
import {decodeHandoffHistory,matchHandoffDetail,matchHandoffNavigation,decodeHandoffDetail,type HandoffHistory,type HandoffDetailQuery,type HandoffNavigation,type HandoffDetail} from '../../../ui/webview/src/handoff-presentation';
export type ResearchClear=Extract<HostMessage,{type:'research.clear'}>;
type MainSelection={projectId:string;viewRevision:number;conversationId:string;mainRevision:string};
type MainProjection={snapshot:CoordinatorSnapshot;history?:CoordinatorHistorySnapshot;handoffs?:HandoffHistory};
export type HandoffNavigationResult={task:ResearchSnapshot;taskHistory?:TaskHistorySnapshot;handoffs?:HandoffHistory}|{main:MainProjection};
export type MainHostMessage={version:1;type:'research.coordinator.offer';snapshot:CoordinatorSnapshot}|({version:1;type:'research.coordinator.snapshot'}&MainProjection)|{version:1;type:'research.task-history.snapshot';history:TaskHistorySnapshot}|{version:1;type:'research.handoff-history.snapshot';history:HandoffHistory}|{version:1;type:'research.handoff-detail.response';requestId:string;detail?:HandoffDetail};
type TaskSelection={projectId:string;expectedRevision:number;taskId:string};
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(value:Record<string,unknown>,expected:string[])=>Object.keys(value).sort().join('|')===[...expected].sort().join('|');
const ready=(v:unknown):boolean=>record(v)&&keys(v,['version','type'])&&v.version===1&&v.type==='research.ready';
/** Render data is scoped to one genuine read-only projection. The only accepted
 * intent is selection of an already issued task row; no RPC command, file,
 * agent, composer submission, run, approval, or synthetic ack is possible. */
export class SharedResearchBridge{
  private ready=false;private taskArchive?:TaskHistorySnapshot;private mainOffer?:CoordinatorSnapshot;private mainActive?:MainProjection;private mainBusy=false;private handoffs?:HandoffHistory;private handoffBusy=false;private handoffRequests=new Set<string>();
  private snapshot?:ResearchSnapshot;
  private acceptedRequests=new Set<string>();private acceptedDetails=new Set<string>();private detailBusy=false;private evidenceBusy=false;private evidenceRequests=new Set<string>();
  constructor(private readonly send:(message:HostMessage)=>void,private readonly selectTask:(selection:TaskSelection)=>void=()=>{},private readonly inspectTaskCard?:(query:TaskCardDetailQuery)=>Promise<TaskCardDetail|undefined>,private readonly sendDetails?:(reply:TaskCardDetailReply)=>void,private readonly inspectMain?:(selection:MainSelection)=>Promise<MainProjection|undefined>,private readonly sendMain?:(message:MainHostMessage)=>void,private readonly inspectHandoff?:(q:HandoffDetailQuery,row:HandoffHistory['rows'][number])=>Promise<HandoffDetail|undefined>,private readonly navigateHandoff?:(q:HandoffNavigation)=>Promise<HandoffNavigationResult|undefined>,private readonly inspectEvidence?:(q:EvidenceQuery)=>Promise<EvidencePage|undefined>,private readonly sendEvidence?:(r:EvidenceResponse)=>void){}
  publish(snapshot:ResearchSnapshot):boolean{
    const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:structuredClone(snapshot)});
    if(!decoded||decoded.type!=='research.snapshot'||decoded.snapshot.progress?.transcriptAvailable!==false){this.clear();return false;}
    this.snapshot=decoded.snapshot;this.evidenceRequests.clear();this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;this.handoffs=undefined;
    if(this.ready){
      // Exact schedule revision may be unchanged after a fresh explicit view.
      // Clear the old presentation before showing the newly reviewed scope.
      this.send({version:1,type:'research.clear'});this.send(decoded);
    }
    return true;
  }
  publishTaskHistory(value:unknown):boolean{
    const h=decodeTaskHistory(value),s=this.snapshot,p=s?.progress;
    if(!h||!s||p?.selection!=='task'||h.projectId!==s.projectId||h.generation!==p.projectGeneration||h.viewRevision!==s.revision||h.taskId!==s.taskId||h.attemptId!==p.lastAttemptId||!p.attempts?.some(a=>a.id===h.attemptId))return false;
    this.taskArchive=h;if(this.ready)this.sendMain?.({version:1,type:'research.task-history.snapshot',history:h});return true;
  }
  publishHandoffHistory(value:unknown):boolean{
    const h=decodeHandoffHistory(value),s=this.snapshot,m=this.mainActive?.snapshot;
    if(!h||!(s?.progress?.selection==='task'?h.projectId===s.projectId&&h.generation===s.progress.projectGeneration&&h.viewRevision===s.revision&&h.participant.kind==='task'&&h.participant.id===s.taskId:m?.main?h.projectId===m.projectId&&h.generation===m.generation&&h.viewRevision===m.viewRevision&&h.participant.kind==='coordinator'&&h.participant.id===m.main.conversationId:false))return false;
    this.handoffs=h;if(this.ready)this.sendMain?.({version:1,type:'research.handoff-history.snapshot',history:h});return true;
  }
  offerMain(value:unknown):boolean{
    const s=decodeCoordinatorSnapshot(value),p=this.snapshot;if(!s?.main||!p||p.progress?.selection!=='project'||s.projectId!==p.projectId||s.generation!==p.progress.projectGeneration||s.viewRevision!==p.revision)return false;
    this.mainOffer=s;if(this.ready)this.sendMain?.({version:1,type:'research.coordinator.offer',snapshot:s});return true;
  }
  receive(raw:unknown):boolean{
    if(ready(raw)&&!this.ready){
      this.ready=true;
      this.send(this.snapshot?{version:1,type:'research.snapshot',snapshot:this.snapshot}:{version:1,type:'research.clear'});if(this.mainActive)this.sendMain?.({version:1,type:'research.coordinator.snapshot',...this.mainActive});else if(this.mainOffer)this.sendMain?.({version:1,type:'research.coordinator.offer',snapshot:this.mainOffer});else if(this.taskArchive)this.sendMain?.({version:1,type:'research.task-history.snapshot',history:this.taskArchive});if(this.handoffs)this.sendMain?.({version:1,type:'research.handoff-history.snapshot',history:this.handoffs});
      return true;
    }
    const current=this.snapshot;
    if(record(raw)&&raw.type==='research.evidence.request'){
      const q=decodeEvidenceQuery(raw.query),id=raw.requestId,p=current?.progress;
      if(!this.ready||!current||this.mainActive||!p?.canReadEvidence||p.selection!=='project'||!q||q.projectId!==current.projectId||q.generation!==p.projectGeneration||q.viewRevision!==current.revision||!this.inspectEvidence||!this.sendEvidence||this.evidenceBusy||this.mainBusy||this.detailBusy||this.handoffBusy||!keys(raw,['version','type','requestId','query'])||raw.version!==1||typeof id!=='string'||!/^[A-Za-z0-9_.:-]{1,128}$/.test(id)||this.evidenceRequests.has(id)||this.evidenceRequests.size>=256)return false;
      this.evidenceRequests.add(id);this.evidenceBusy=true;
      void this.inspectEvidence(q).then(page=>{if(this.ready&&this.snapshot===current&&!this.mainActive)this.sendEvidence!({version:1,type:'research.evidence.response',requestId:id,page:decodeEvidencePage(page,q)})}).catch(()=>{if(this.ready&&this.snapshot===current)this.sendEvidence!({version:1,type:'research.evidence.response',requestId:id})}).finally(()=>{this.evidenceBusy=false});return true;
    }
    if(record(raw)&&(raw.type==='research.handoff-detail.request'||raw.type==='research.handoff.navigate')){
      const h=this.handoffs;if(!this.ready||!h||this.handoffBusy||this.mainBusy||this.detailBusy||!this.sendMain||!keys(raw,['version','type','requestId','query'])||raw.version!==1||typeof raw.requestId!=='string'||!/^[A-Za-z0-9_.:-]{1,128}$/.test(raw.requestId)||this.handoffRequests.has(raw.requestId)||this.handoffRequests.size>=256)return false;
      const id=raw.requestId;this.handoffRequests.add(id);
      if(raw.type==='research.handoff-detail.request'){
        const q=matchHandoffDetail(h,raw.query),row=q&&h.rows.find(r=>r.eventId===q.eventId);if(!q||!row||!this.inspectHandoff)return false;
        this.handoffBusy=true;void this.inspectHandoff(q,row).then(v=>{const d=decodeHandoffDetail(v,q,row);if(this.ready&&this.handoffs===h)this.sendMain!({version:1,type:'research.handoff-detail.response',requestId:id,detail:d})}).catch(()=>{if(this.ready&&this.handoffs===h)this.sendMain!({version:1,type:'research.handoff-detail.response',requestId:id})}).finally(()=>{this.handoffBusy=false});return true;
      }
      const q=matchHandoffNavigation(h,raw.query);if(!q||!this.navigateHandoff)return false;
      this.handoffBusy=true;void this.navigateHandoff(q).then(result=>{
        if(!result||!this.ready||this.handoffs!==h)return;
        if('task'in result){const s=result.task;if(q.target.kind!=='task'||s.projectId!==q.projectId||s.taskId!==q.target.id||s.revision!==q.viewRevision||s.progress?.projectGeneration!==q.generation)return;
          if(this.publish(s)){if(result.taskHistory)this.publishTaskHistory(result.taskHistory);if(result.handoffs)this.publishHandoffHistory(result.handoffs)}
        }else{
          const m=decodeCoordinatorSnapshot(result.main.snapshot);if(q.target.kind!=='coordinator'||!m?.main||m.main.conversationId!==q.target.id||m.projectId!==q.projectId||m.generation!==q.generation||m.viewRevision!==q.viewRevision)return;
          const history=result.main.history===undefined?undefined:decodeCoordinatorHistory(result.main.history);
          if(result.main.history&&(!history||history.projectId!==m.projectId||history.generation!==m.generation||history.viewRevision!==m.viewRevision||history.conversationId!==m.main.conversationId||history.mainRevision!==m.main.revision))return;
          this.snapshot=undefined;this.taskArchive=undefined;this.mainOffer=undefined;this.handoffs=undefined;this.mainActive={snapshot:m,...(history?{history}:{})};this.sendMain!({version:1,type:'research.coordinator.snapshot',...this.mainActive});
          if(result.main.handoffs)this.publishHandoffHistory(result.main.handoffs);
        }
      }).catch(()=>undefined).finally(()=>{this.handoffBusy=false});return true;
    }
    if(record(raw)&&raw.type==='research.coordinator.select'){
      const offer=this.mainOffer,main=offer?.main;if(!this.ready||!current||!main||!offer||this.mainBusy||this.detailBusy||!this.inspectMain||!this.sendMain||!keys(raw,['version','type','projectId','viewRevision','conversationId','mainRevision'])||raw.version!==1||raw.projectId!==offer.projectId||raw.viewRevision!==offer.viewRevision||raw.conversationId!==main.conversationId||raw.mainRevision!==main.revision)return false;
      this.mainBusy=true;void this.inspectMain({projectId:offer.projectId,viewRevision:offer.viewRevision,conversationId:main.conversationId,mainRevision:main.revision}).then(value=>{
        if(!value||this.snapshot!==current||this.mainOffer!==offer||!this.ready)return;
        const s=decodeCoordinatorSnapshot(value.snapshot),history=value.history===undefined?undefined:decodeCoordinatorHistory(value.history);
        if(!s?.main||s.projectId!==offer.projectId||s.generation!==offer.generation||s.viewRevision!==offer.viewRevision||s.main.conversationId!==main.conversationId||s.main.revision!==main.revision||value.history!==undefined&&(!history||history.projectId!==s.projectId||history.generation!==s.generation||history.viewRevision!==s.viewRevision||history.conversationId!==main.conversationId||history.mainRevision!==main.revision))return;
        this.mainActive={snapshot:s,...(history?{history}:{})};this.snapshot=undefined;this.mainOffer=undefined;this.handoffs=undefined;this.sendMain!({version:1,type:'research.coordinator.snapshot',...this.mainActive});if(value.handoffs)this.publishHandoffHistory(value.handoffs);
      }).catch(()=>undefined).finally(()=>{this.mainBusy=false});return true;
    }
    const detailRequest=decodeTaskCardDetailRequest(raw);
    if(detailRequest){
      const q=detailRequest.query;
      if(!this.ready||!current||current.progress?.selection!=='project'||current.taskId!==current.projectId||q.projectId!==current.projectId||q.generation!==current.progress.projectGeneration||q.revision!==current.revision||!current.progress.tasks?.some(t=>t.id===q.taskId&&(q.taskRevision===undefined||q.taskRevision===t.taskRevision))||!this.inspectTaskCard||!this.sendDetails||this.detailBusy||this.acceptedDetails.has(detailRequest.requestId)||this.acceptedDetails.size>=256)return false;
      this.acceptedDetails.add(detailRequest.requestId);this.detailBusy=true;
      // Independent inspection never clears or selects a task. The model
      // rechecks exact project generation, task revision and view lifetime.
      void Promise.resolve().then(()=>this.inspectTaskCard!(q)).then(value=>{const detail=decodeTaskCardDetail(value,q);if(detail&&this.ready&&this.snapshot===current)this.sendDetails!({version:1,type:'research.task-card-details.response',requestId:detailRequest.requestId,detail})}).catch(()=>undefined).finally(()=>{this.detailBusy=false});return true;
    }
    if(!this.ready||!current||current.progress?.selection!=='project'||!current.progress.canSelectTask||!record(raw)||
       !keys(raw,['version','type','projectId','taskId','expectedRevision','requestId','command'])||
       raw.version!==1||raw.type!=='research.intent'||raw.projectId!==current.projectId||raw.taskId!==current.taskId||raw.expectedRevision!==current.revision||
       typeof raw.requestId!=='string'||!/^[A-Za-z0-9_.:-]{1,128}$/.test(raw.requestId)||
       this.acceptedRequests.has(raw.requestId)||this.acceptedRequests.size>=256||
       !record(raw.command)||!keys(raw.command,['kind','taskId'])||raw.command.kind!=='select_task'||typeof raw.command.taskId!=='string')return false;
    const taskId=raw.command.taskId;
    if(!current.progress.tasks?.some(task=>task.id===taskId))return false;
    const selection={projectId:current.projectId,expectedRevision:current.revision,taskId};
    this.acceptedRequests.add(raw.requestId);
    this.clear();this.selectTask(selection);return true;
  }
  clear(){this.snapshot=undefined;this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;this.handoffs=undefined;if(this.ready)this.send({version:1,type:'research.clear'});}
  dispose(){this.snapshot=undefined;this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;this.handoffs=undefined;this.handoffRequests.clear();this.ready=false;this.acceptedRequests.clear();this.acceptedDetails.clear();}
}
