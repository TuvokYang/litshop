// Shared host adapter for the explicitly bound synthetic application RPC.
// No optimistic acknowledgement, quotas, model capability or inferred tool use.
import {SyntheticAgentApplicationClient,Phase,Operation} from './synthetic_agent_client';
import type {SyntheticAgentStatus} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeSyntheticView,sameSyntheticRef,type SyntheticAgentView,type SyntheticControl,type SyntheticSessionRef,type SyntheticPhase} from '../../../ui/webview/src/synthetic-agent-contract';
import type {ResearchSnapshot,ConversationItem,TaskState} from '../../../ui/webview/src/contracts';
import {RpcProblem} from './rpc';
const phases:Record<number,SyntheticPhase>={[Phase.DISCONNECTED]:'disconnected',[Phase.OPENING]:'opening',[Phase.READY]:'ready',[Phase.RUNNING]:'running',[Phase.CLOSING]:'closing',[Phase.CLOSED]:'closed',[Phase.FAILED]:'failed'};
const displayPhase:Record<SyntheticPhase,TaskState>={disconnected:'pending',opening:'claimed',ready:'pending',running:'running',closing:'running',closed:'completed',failed:'failed'};
const ref=(s:SyntheticAgentStatus):SyntheticSessionRef=>({ownerSession:s.ownerSession,viewId:s.viewId,projectId:s.projectId,projectGeneration:s.projectGeneration.toString(),profileId:s.profileId,runtimeRevision:s.runtimeRevision.toString(),...(s.conversationId?{conversationId:s.conversationId}:{}),...(s.sessionEpoch?{sessionEpoch:s.sessionEpoch}:{}),...(s.activeTurn!==undefined?{activeTurn:s.activeTurn.toString()}:{}),...(s.completedTurn!==undefined?{completedTurn:s.completedTurn.toString()}:{})});
export function syntheticAgentProjection(s:SyntheticAgentStatus,revision:number,receipt?:ResearchSnapshot['submissionResult']):SyntheticAgentView{
 const phase=phases[s.phase],session=ref(s),messages:ConversationItem[]=[];
 const append=(turn:bigint,user?:string,agent?:string)=>{if(user!==undefined)messages.push({id:'turn:'+turn+':user',kind:'user',text:user});if(agent!==undefined&&agent!=='')messages.push({id:'turn:'+turn+':assistant',kind:'assistant',text:agent})};
 for(const h of s.history)append(h.turn,h.userText,h.agentText);
 const active=s.activeTurn!==undefined&&!s.history.some(h=>h.turn===s.activeTurn);
 if(active)append(s.activeTurn!,s.activeUserText,s.activeAgentText);
 const snapshot:ResearchSnapshot={projectId:s.projectId,taskId:s.conversationId??s.ownerSession,revision,taskTitle:'Synthetic ACP acceptance',role:'coordinator',status:displayPhase[phase],todos:[],messages,canSend:s.canSend,canStop:s.canStop,canAttach:false,queueModes:[],queue:[],attachments:[],
 agents:{choices:[{id:s.profileId,label:s.profileName}],selectable:s.phase===Phase.DISCONNECTED,...(s.conversationId?{currentId:s.profileId}:{})},
 ...(s.conversationId&&!s.historyTruncated&&!s.archiveFailed?{stats:{rounds:s.history.length+(active?1:0)}}:{}),...(receipt?{submissionResult:receipt}:{})};
 const result=decodeSyntheticView({version:1,session,phase,workerReaped:s.workerReaped,historyTruncated:s.historyTruncated,archiveFailed:s.archiveFailed,snapshot});
 if(!result)throw new RpcProblem('Invalid synthetic ACP presentation');return result;
}
export class SyntheticAgentSessionModel{
 private current?:{native:SyntheticAgentStatus;view:SyntheticAgentView};private revision=0;private busy=false;
 constructor(private readonly client:SyntheticAgentApplicationClient){}
 get ownerSession(){return this.client.ownerSession}
 get isClosed(){return this.client.isClosed}
 private async issue(receipt?:ResearchSnapshot['submissionResult']){
  this.current=undefined;const native=await this.client.status();const view=syntheticAgentProjection(native,++this.revision,receipt);this.current={native,view};return view;
 }
 async status(){
  if(this.busy)throw new RpcProblem('Synthetic ACP scope busy',-32101);
  this.busy=true;try{return await this.issue()}finally{this.busy=false}
 }
 async control(request:SyntheticControl){
  const current=this.current;if(this.busy||!current||request.viewRevision!==current.view.snapshot.revision||!sameSyntheticRef(request.session,current.view.session))throw new RpcProblem('Synthetic ACP view stale',-32101);
  // The native token is consumed before dispatch. Only the exact fixed
  // profile and present, allowed turn can authorize a control.
  const {native}=current,op=request.operation;
  const operation=op==='connect'&&native.phase===Phase.DISCONNECTED?Operation.CONNECT:op==='send'&&native.canSend?Operation.SEND:op==='stop'&&native.canStop?Operation.STOP:op==='close'&&native.conversationId&&!native.workerReaped&&native.phase!==Phase.CLOSING?Operation.CLOSE:undefined;
  if(operation===undefined)throw new RpcProblem('Synthetic ACP control unavailable',-32602);
  this.current=undefined;this.busy=true;
  try{const result=await this.client.control(native,operation,request.text);return {view:await this.issue(op==='send'?{requestId:request.requestId,accepted:true}:undefined),...(result.admittedTurn!==undefined?{admittedTurn:result.admittedTurn.toString()}:{})}}
  finally{this.busy=false}
 }
 async dispose(){this.current=undefined;await this.client.dispose()}
}
