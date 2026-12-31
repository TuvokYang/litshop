// Explicit synthetic acceptance lane only. This redacted JSON transport does
// not grant ordinary research, profile, file, policy or network operations.
import {decodeHostMessage,type ResearchSnapshot,type CommandEnvelope} from './contracts.js';
export const SYNTHETIC_PROFILE='Synthetic ACP peer (not a model)';
export type SyntheticPhase='disconnected'|'opening'|'ready'|'running'|'closing'|'closed'|'failed';
export interface SyntheticSessionRef{ownerSession:string;viewId:string;projectId:string;projectGeneration:string;profileId:string;runtimeRevision:string;conversationId?:string;sessionEpoch?:string;activeTurn?:string;completedTurn?:string}
export interface SyntheticAgentView{version:1;session:SyntheticSessionRef;phase:SyntheticPhase;workerReaped:boolean;historyTruncated:boolean;archiveFailed:boolean;snapshot:ResearchSnapshot}
export interface SyntheticControl{session:SyntheticSessionRef;viewRevision:number;requestId:string;operation:'connect'|'send'|'stop'|'close';text?:string}
const rec=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const only=(v:unknown,keys:readonly string[]):v is Record<string,unknown>=>rec(v)&&Object.keys(v).every(k=>keys.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const decimal=(v:unknown,positive=false):v is string=>typeof v==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(v)&&BigInt(v)<=18446744073709551615n&&(!positive||v!=='0');
const opt=(v:unknown,f:(x:unknown)=>boolean)=>v===undefined||f(v);
const positiveInt=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
const reqId=(v:unknown):v is string=>typeof v==='string'&&/^[A-Za-z0-9_.:-]{1,128}$/.test(v);
const bool=(v:unknown)=>typeof v==='boolean';
const validText=(v:unknown,max:number)=>typeof v==='string'&&new TextEncoder().encode(v).length<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v)&&!/[\uD800-\uDFFF]/u.test(v);
export function decodeSyntheticRef(v:unknown):SyntheticSessionRef|undefined{
 if(!only(v,['ownerSession','viewId','projectId','projectGeneration','profileId','runtimeRevision','conversationId','sessionEpoch','activeTurn','completedTurn'])||!uuid(v.ownerSession)||!uuid(v.viewId)||!uuid(v.projectId)||v.projectId===v.ownerSession||!uuid(v.profileId)||!decimal(v.projectGeneration,true)||!decimal(v.runtimeRevision)||!opt(v.conversationId,uuid)||!opt(v.sessionEpoch,uuid)||v.sessionEpoch!==undefined&&v.conversationId===undefined||!opt(v.activeTurn,x=>decimal(x,true))||!opt(v.completedTurn,x=>decimal(x,true)))return;
 return v as unknown as SyntheticSessionRef;
}
export function sameSyntheticRef(a:SyntheticSessionRef,b:SyntheticSessionRef):boolean{
 return a.ownerSession===b.ownerSession&&a.viewId===b.viewId&&a.projectId===b.projectId&&a.projectGeneration===b.projectGeneration&&a.profileId===b.profileId&&a.runtimeRevision===b.runtimeRevision&&a.conversationId===b.conversationId&&a.sessionEpoch===b.sessionEpoch&&a.activeTurn===b.activeTurn&&a.completedTurn===b.completedTurn;
}
export function decodeSyntheticControl(v:unknown):SyntheticControl|undefined{
 if(!only(v,['session','viewRevision','requestId','operation','text'])||!decodeSyntheticRef(v.session)||!positiveInt(v.viewRevision)||!reqId(v.requestId)||typeof v.operation!=='string'||!['connect','send','stop','close'].includes(v.operation))return;
 if(v.operation==='send'?(!validText(v.text,4096)||!(v.text as string).trim()):v.text!==undefined)return;
 return v as unknown as SyntheticControl;
}
export function decodeSyntheticView(v:unknown):SyntheticAgentView|undefined{
 if(!only(v,['version','session','phase','workerReaped','historyTruncated','archiveFailed','snapshot'])||v.version!==1||typeof v.phase!=='string'||!['disconnected','opening','ready','running','closing','closed','failed'].includes(v.phase)||!bool(v.workerReaped)||!bool(v.historyTruncated)||!bool(v.archiveFailed))return;
 const session=decodeSyntheticRef(v.session);if(!session)return;
 const m=decodeHostMessage({version:1,type:'research.snapshot',snapshot:v.snapshot});if(m?.type!=='research.snapshot')return;
 const s=m.snapshot;
 if(!only(s,['projectId','taskId','revision','locale','taskTitle','role','status','todos','messages','canSend','canStop','canAttach','queueModes','queue','attachments','agents','stats','submissionResult'])||s.projectId!==session.projectId||s.taskId!==(session.conversationId??session.ownerSession)||!positiveInt(s.revision)||s.role!=='coordinator'||s.todos.length||s.canAttach||s.queueModes.length||s.queue.length||s.attachments.length||s.messages.length>34||s.canSend&&(v.phase!=='ready'||v.archiveFailed||v.workerReaped||!session.sessionEpoch)||s.canStop&&(v.phase!=='running'||!session.activeTurn||v.workerReaped))return;
 const g=s.agents;if(!g||!only(g,['currentId','choices','selectable'])||g.choices.length!==1||!only(g.choices[0],['id','label'])||g.choices[0]?.id!==session.profileId||g.choices[0].label!==SYNTHETIC_PROFILE||g.selectable!==(v.phase==='disconnected')||g.currentId!==(session.conversationId?session.profileId:undefined))return;
 if(s.stats!==undefined&&(!only(s.stats,['rounds'])||typeof s.stats.rounds!=='number'||!Number.isSafeInteger(s.stats.rounds)||s.stats.rounds<0||s.stats.rounds>16||!session.conversationId||v.archiveFailed||v.historyTruncated))return;
 const ids=new Set<string>();for(const message of s.messages){if(!only(message,['id','kind','text'])||!['user','assistant'].includes(message.kind)||!/^turn:[1-9][0-9]{0,19}:(user|assistant)$/.test(message.id)||!message.id.endsWith(':'+message.kind)||ids.has(message.id)||!validText(message.text,message.kind==='user'?4096:4352))return;ids.add(message.id)}
 if(s.submissionResult&&(!only(s.submissionResult,['requestId','accepted'])||!reqId(s.submissionResult.requestId)))return;
 return v as unknown as SyntheticAgentView;
}
export function syntheticIntent(view:SyntheticAgentView,intent:CommandEnvelope):SyntheticControl|undefined{
 const s=view.snapshot;if(intent.version!==1||intent.type!=='research.intent'||intent.projectId!==s.projectId||intent.taskId!==s.taskId||intent.expectedRevision!==s.revision||!reqId(intent.requestId))return;
 const c=intent.command;let control:unknown;
 if(c.kind==='choose'&&c.field==='agent'&&c.id===view.session.profileId&&s.agents?.selectable)control={operation:'connect'};
 else if(c.kind==='submit'&&c.when===undefined&&s.canSend)control={operation:'send',text:c.text};
 else if(c.kind==='stop'&&s.canStop)control={operation:'stop'};
 else return;
 return decodeSyntheticControl({session:view.session,viewRevision:s.revision,requestId:intent.requestId,...control as object});
}
