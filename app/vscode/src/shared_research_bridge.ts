import {decodeHostMessage,type HostMessage,type ResearchSnapshot} from '../../../ui/webview/src/contracts';
export type ResearchClear=Extract<HostMessage,{type:'research.clear'}>;
type TaskSelection={projectId:string;expectedRevision:number;taskId:string};
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(value:Record<string,unknown>,expected:string[])=>Object.keys(value).sort().join('|')===[...expected].sort().join('|');
const ready=(v:unknown):boolean=>record(v)&&keys(v,['version','type'])&&v.version===1&&v.type==='research.ready';
/** Render data is scoped to one genuine read-only projection. The only accepted
 * intent is selection of an already issued task row; no RPC command, file,
 * agent, composer submission, run, approval, or synthetic ack is possible. */
export class SharedResearchBridge{
  private ready=false;
  private snapshot?:ResearchSnapshot;
  private acceptedRequests=new Set<string>();
  constructor(private readonly send:(message:HostMessage)=>void,private readonly selectTask:(selection:TaskSelection)=>void=()=>{}){}
  publish(snapshot:ResearchSnapshot):boolean{
    const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:structuredClone(snapshot)});
    if(!decoded||decoded.type!=='research.snapshot'||decoded.snapshot.progress?.transcriptAvailable!==false){this.clear();return false;}
    this.snapshot=decoded.snapshot;
    if(this.ready){
      // Exact schedule revision may be unchanged after a fresh explicit view.
      // Clear the old presentation before showing the newly reviewed scope.
      this.send({version:1,type:'research.clear'});this.send(decoded);
    }
    return true;
  }
  receive(raw:unknown):boolean{
    if(ready(raw)&&!this.ready){
      this.ready=true;
      this.send(this.snapshot?{version:1,type:'research.snapshot',snapshot:this.snapshot}:{version:1,type:'research.clear'});
      return true;
    }
    const current=this.snapshot;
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
  clear(){this.snapshot=undefined;if(this.ready)this.send({version:1,type:'research.clear'});}
  dispose(){this.snapshot=undefined;this.ready=false;this.acceptedRequests.clear();}
}
