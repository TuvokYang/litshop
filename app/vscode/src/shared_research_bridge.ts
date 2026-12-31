import {decodeHostMessage,type HostMessage,type ResearchSnapshot} from '../../../ui/webview/src/contracts';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';
import {decodeCoordinatorHistory,decodeTaskHistory,type CoordinatorHistorySnapshot,type TaskHistorySnapshot} from '../../../ui/webview/src/coordinator-history-presentation';
import {decodeTaskCardDetailRequest,decodeTaskCardDetail,type TaskCardDetailReply,type TaskCardDetailQuery,type TaskCardDetail} from '../../../ui/webview/src/task-card-details';
export type ResearchClear=Extract<HostMessage,{type:'research.clear'}>;
type MainSelection={projectId:string;viewRevision:number;conversationId:string;mainRevision:string};
type MainProjection={snapshot:CoordinatorSnapshot;history?:CoordinatorHistorySnapshot};
export type MainHostMessage={version:1;type:'research.coordinator.offer';snapshot:CoordinatorSnapshot}|({version:1;type:'research.coordinator.snapshot'}&MainProjection)|{version:1;type:'research.task-history.snapshot';history:TaskHistorySnapshot};
type TaskSelection={projectId:string;expectedRevision:number;taskId:string};
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(value:Record<string,unknown>,expected:string[])=>Object.keys(value).sort().join('|')===[...expected].sort().join('|');
const ready=(v:unknown):boolean=>record(v)&&keys(v,['version','type'])&&v.version===1&&v.type==='research.ready';
/** Render data is scoped to one genuine read-only projection. The only accepted
 * intent is selection of an already issued task row; no RPC command, file,
 * agent, composer submission, run, approval, or synthetic ack is possible. */
export class SharedResearchBridge{
  private ready=false;private taskArchive?:TaskHistorySnapshot;private mainOffer?:CoordinatorSnapshot;private mainActive?:MainProjection;private mainBusy=false;
  private snapshot?:ResearchSnapshot;
  private acceptedRequests=new Set<string>();private acceptedDetails=new Set<string>();private detailBusy=false;
  constructor(private readonly send:(message:HostMessage)=>void,private readonly selectTask:(selection:TaskSelection)=>void=()=>{},private readonly inspectTaskCard?:(query:TaskCardDetailQuery)=>Promise<TaskCardDetail|undefined>,private readonly sendDetails?:(reply:TaskCardDetailReply)=>void,private readonly inspectMain?:(selection:MainSelection)=>Promise<MainProjection|undefined>,private readonly sendMain?:(message:MainHostMessage)=>void){}
  publish(snapshot:ResearchSnapshot):boolean{
    const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:structuredClone(snapshot)});
    if(!decoded||decoded.type!=='research.snapshot'||decoded.snapshot.progress?.transcriptAvailable!==false){this.clear();return false;}
    this.snapshot=decoded.snapshot;this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;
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
  offerMain(value:unknown):boolean{
    const s=decodeCoordinatorSnapshot(value),p=this.snapshot;if(!s?.main||!p||p.progress?.selection!=='project'||s.projectId!==p.projectId||s.generation!==p.progress.projectGeneration||s.viewRevision!==p.revision)return false;
    this.mainOffer=s;if(this.ready)this.sendMain?.({version:1,type:'research.coordinator.offer',snapshot:s});return true;
  }
  receive(raw:unknown):boolean{
    if(ready(raw)&&!this.ready){
      this.ready=true;
      this.send(this.snapshot?{version:1,type:'research.snapshot',snapshot:this.snapshot}:{version:1,type:'research.clear'});if(this.mainActive)this.sendMain?.({version:1,type:'research.coordinator.snapshot',...this.mainActive});else if(this.mainOffer)this.sendMain?.({version:1,type:'research.coordinator.offer',snapshot:this.mainOffer});else if(this.taskArchive)this.sendMain?.({version:1,type:'research.task-history.snapshot',history:this.taskArchive});
      return true;
    }
    const current=this.snapshot;
    if(record(raw)&&raw.type==='research.coordinator.select'){
      const offer=this.mainOffer,main=offer?.main;if(!this.ready||!current||!main||!offer||this.mainBusy||this.detailBusy||!this.inspectMain||!this.sendMain||!keys(raw,['version','type','projectId','viewRevision','conversationId','mainRevision'])||raw.version!==1||raw.projectId!==offer.projectId||raw.viewRevision!==offer.viewRevision||raw.conversationId!==main.conversationId||raw.mainRevision!==main.revision)return false;
      this.mainBusy=true;void this.inspectMain({projectId:offer.projectId,viewRevision:offer.viewRevision,conversationId:main.conversationId,mainRevision:main.revision}).then(value=>{
        if(!value||this.snapshot!==current||this.mainOffer!==offer||!this.ready)return;
        const s=decodeCoordinatorSnapshot(value.snapshot),history=value.history===undefined?undefined:decodeCoordinatorHistory(value.history);
        if(!s?.main||s.projectId!==offer.projectId||s.generation!==offer.generation||s.viewRevision!==offer.viewRevision||s.main.conversationId!==main.conversationId||s.main.revision!==main.revision||value.history!==undefined&&(!history||history.projectId!==s.projectId||history.generation!==s.generation||history.viewRevision!==s.viewRevision||history.conversationId!==main.conversationId||history.mainRevision!==main.revision))return;
        this.mainActive={snapshot:s,...(history?{history}:{})};this.snapshot=undefined;this.mainOffer=undefined;this.sendMain!({version:1,type:'research.coordinator.snapshot',...this.mainActive});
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
  clear(){this.snapshot=undefined;this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;if(this.ready)this.send({version:1,type:'research.clear'});}
  dispose(){this.snapshot=undefined;this.taskArchive=undefined;this.mainOffer=undefined;this.mainActive=undefined;this.ready=false;this.acceptedRequests.clear();this.acceptedDetails.clear();}
}
