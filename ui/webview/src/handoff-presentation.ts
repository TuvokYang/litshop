// Same journal event shown from the exact source or target participant. IDs
// are scoped navigation witnesses, never displayed as names or tool grants.
import {isWorkspaceRelativePath,type Role} from './contracts.js';
export type ParticipantKind='task'|'coordinator';
export type HandoffKind='evidence'|'experiment_plan'|'result'|'verification'|'review_request'|'review_feedback'|'phase_report';
export type HandoffState='queued'|'offered'|'retry_pending'|'exhausted'|'host_acknowledged'|'uncertain'|'api_claimed'|'api_admitted'|'api_uncertain';
export interface HandoffParticipant {kind:ParticipantKind;id:string}
export interface HandoffEndpoint extends HandoffParticipant {title?:string;role?:Role;location?:'exact'|'historical'|'unavailable'}
export interface HandoffQuery {projectId:string;generation:string;viewRevision:number;participant:HandoffParticipant}
export interface HandoffRoute {outputPort:string;inputSlot:string;graphRevision:string;schemaKind:1|2|3|4|5|6|7;schemaVersion:1;sourceTurn:string;protocol:'native'|'xml'}
export interface HandoffOwnerReplacement {ownerReviewed:true;archivedSourceStatus:'completed'|'failed'|'cancelled'|'interrupted'}
export interface HandoffRow{eventId:string;sequence:string;generation:string;revision:string;endpointWitness?:string;route?:HandoffRoute;ownerReplacement?:HandoffOwnerReplacement;source:HandoffEndpoint;target:HandoffEndpoint;direction:'incoming'|'outgoing';kind:HandoffKind;state:HandoffState;summary:string;createdMs:number;updatedMs:number;attempts:number;referenceCount:number;artifactCount:number;todoCount:number}
export interface HandoffHistory extends HandoffQuery {rows:HandoffRow[];hasMore:boolean}
export interface HandoffDetailQuery extends HandoffQuery {eventId:string}
export interface HandoffNavigation extends HandoffDetailQuery {target:HandoffParticipant}
export interface HandoffDetail extends HandoffDetailQuery{
 references:{status:'attached'|'missing'|'detached';doi?:string;page?:number;section?:string}[];
 artifacts:string[];todoCount:number;verification?:{category:'literature_authenticity'|'citation_support'|'experiment_reproduction'|'code_reproduction';outcome:'supported'|'not_supported'|'inconclusive';summary:string;referenceCount:number;artifactCount:number};
}
const rec=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v);
const uint=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const number=(v:unknown,max=Number.MAX_SAFE_INTEGER):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0&&v<=max;
const text=(v:unknown,max:number,multiline=false):v is string=>typeof v==='string'&&!!v.trim()&&new TextEncoder().encode(v).length<=max*4&&Array.from(v).length<=max&&!(multiline?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/[\u0000-\u001f\u007f-\u009f]/u).test(v);
const kind=(v:unknown):v is ParticipantKind=>v==='task'||v==='coordinator';
const role=(v:unknown):v is Role=>typeof v==='string'&&['coordinator','executor','verifier','writer','reviewer','researcher'].includes(v);
const participant=(v:unknown):v is HandoffParticipant=>rec(v)&&keys(v,['kind','id'])&&kind(v.kind)&&uuid(v.id);
const endpoint=(v:unknown):v is HandoffEndpoint=>rec(v)&&keys(v,['kind','id'],['title','role','location'])&&kind(v.kind)&&uuid(v.id)&&(v.title===undefined||text(v.title,128))&&(v.role===undefined||role(v.role))&&(v.kind!=='coordinator'||v.role===undefined||v.role==='coordinator')&&(v.kind!=='task'||v.role!=='coordinator')&&(v.location===undefined||['exact','historical','unavailable'].includes(String(v.location)))&&(!(v.kind==='task'&&(v.location==='historical'||v.location==='unavailable'))||v.role===undefined);
const same=(a:HandoffParticipant,b:HandoffParticipant)=>a.kind===b.kind&&a.id===b.id;
const queryKeys=['projectId','generation','viewRevision','participant'];
function query(v:Record<string,unknown>):HandoffQuery|undefined{
 if(!uuid(v.projectId)||!uint(v.generation)||!number(v.viewRevision)||v.viewRevision<1||!participant(v.participant)||v.participant.id===v.projectId)return;
 return {projectId:v.projectId,generation:v.generation,viewRevision:v.viewRevision,participant:v.participant};
}
export function decodeHandoffQuery(v:unknown):HandoffQuery|undefined{return rec(v)&&keys(v,queryKeys)?query(v):undefined}
export function sameHandoffQuery(a:HandoffQuery,b:HandoffQuery){return a.projectId===b.projectId&&a.generation===b.generation&&a.viewRevision===b.viewRevision&&same(a.participant,b.participant)}
export function decodeHandoffDetailQuery(v:unknown):HandoffDetailQuery|undefined{
 if(!rec(v)||!keys(v,[...queryKeys,'eventId'])||!uuid(v.eventId))return;const q=query(v);if(q)return {...q,eventId:v.eventId};
}
export function decodeHandoffNavigation(v:unknown):HandoffNavigation|undefined{
 if(!rec(v)||!keys(v,[...queryKeys,'eventId','target'])||!uuid(v.eventId)||!participant(v.target))return;const q=query(v);if(q&&!same(q.participant,v.target)&&v.target.id!==q.projectId)return {...q,eventId:v.eventId,target:v.target};
}
export function counterpart(row:HandoffRow){return row.direction==='incoming'?row.source:row.target}
export function matchHandoffNavigation(history:HandoffHistory,v:unknown):HandoffNavigation|undefined{
 const n=decodeHandoffNavigation(v);if(!n||!sameHandoffQuery(n,history))return;
 const row=history.rows.find(r=>r.eventId===n.eventId);if(row&&same(counterpart(row),n.target)&&counterpart(row).title&&counterpart(row).location==='exact')return n;
}
export function matchHandoffDetail(history:HandoffHistory,v:unknown):HandoffDetailQuery|undefined{
 const q=decodeHandoffDetailQuery(v);if(q&&sameHandoffQuery(q,history)&&history.rows.some(r=>r.eventId===q.eventId))return q;
}
const port=(v:unknown):v is string=>typeof v==='string'&&/^[a-z][a-z0-9_]{0,63}$/.test(v);
export function decodeHandoffRoute(v:unknown):HandoffRoute|undefined{if(!rec(v)||!keys(v,['outputPort','inputSlot','graphRevision','schemaKind','schemaVersion','sourceTurn','protocol'])||!port(v.outputPort)||!port(v.inputSlot)||!uint(v.graphRevision)||!number(v.schemaKind,7)||v.schemaKind===0||v.schemaVersion!==1||!uint(v.sourceTurn)||(v.protocol!=='native'&&v.protocol!=='xml'))return;return v as unknown as HandoffRoute}
const handoffKinds=['evidence','experiment_plan','result','verification','review_request','review_feedback','phase_report'] as const;
const handoffStates=['queued','offered','retry_pending','exhausted','host_acknowledged','uncertain','api_claimed','api_admitted','api_uncertain'] as const;
export function decodeHandoffHistory(v:unknown):HandoffHistory|undefined{
 try{
 if(!rec(v)||!keys(v,[...queryKeys,'rows','hasMore'])||!Array.isArray(v.rows)||v.rows.length>256||typeof v.hasMore!=='boolean')return;
 const q=query(v);if(!q)return;const rows:HandoffRow[]=[];let previous=0n;const seen=new Set<string>();
 for(const r of v.rows){
  if(!rec(r)||!keys(r,['eventId','sequence','generation','revision','source','target','direction','kind','state','summary','createdMs','updatedMs','attempts','referenceCount','artifactCount','todoCount'],['endpointWitness','route','ownerReplacement'])||r.route!==undefined&&!decodeHandoffRoute(r.route)||r.endpointWitness!==undefined&&(typeof r.endpointWitness!=='string'||!/^[a-f0-9]{64}$/.test(r.endpointWitness))||!uuid(r.eventId)||seen.has(r.eventId)||!uint(r.sequence)||BigInt(r.sequence)<=previous||BigInt(r.sequence)>BigInt(q.viewRevision)||!uint(r.generation)||BigInt(r.generation)>BigInt(q.generation)||!uint(r.revision)||BigInt(r.revision)<BigInt(r.sequence)||BigInt(r.revision)>BigInt(q.viewRevision)||!endpoint(r.source)||!endpoint(r.target)||(r.source.location==='exact'||r.target.location==='exact')&&r.generation!==q.generation||r.source.id===r.target.id||r.source.id===q.projectId||r.target.id===q.projectId||r.direction!=='incoming'&&r.direction!=='outgoing'||!same(r.direction==='incoming'?r.target:r.source,q.participant)||!handoffKinds.includes(r.kind as HandoffKind)||!handoffStates.includes(r.state as HandoffState)||!text(r.summary,128)||!number(r.createdMs,8.64e15)||r.createdMs===0||!number(r.updatedMs,8.64e15)||r.updatedMs<r.createdMs||!number(r.attempts,3)||!number(r.referenceCount,16)||!number(r.artifactCount,16)||!number(r.todoCount,32))return;
  if(r.ownerReplacement!==undefined&&(!rec(r.ownerReplacement)||!keys(r.ownerReplacement,['ownerReviewed','archivedSourceStatus'])||r.ownerReplacement.ownerReviewed!==true||!['completed','failed','cancelled','interrupted'].includes(String(r.ownerReplacement.archivedSourceStatus))||r.kind!=='phase_report'||r.source.kind!=='task'||r.target.kind!=='task'||r.route!==undefined))return;
  if(r.route!==undefined){const route=decodeHandoffRoute(r.route)!;const expected=({1:'experiment_plan',2:'result',3:'verification',4:'evidence',5:'verification',6:'verification',7:'verification'} as const)[route.schemaKind];if(r.kind!==expected||r.source.kind!=='task'||r.target.kind!=='task')return}
  previous=BigInt(r.sequence);seen.add(r.eventId);rows.push(r as unknown as HandoffRow);
 }
 return {...q,rows,hasMore:v.hasMore};
 }catch{return undefined}
}
const safeRelative=(v:unknown):v is string=>isWorkspaceRelativePath(v);
export function decodeHandoffDetail(v:unknown,q:HandoffDetailQuery,row:HandoffRow):HandoffDetail|undefined{
 if(!rec(v)||!keys(v,[...queryKeys,'eventId','references','artifacts','todoCount'],['verification'])||v.eventId!==q.eventId||!query(v)||!sameHandoffQuery(query(v)!,q)||!Array.isArray(v.references)||v.references.length!==row.referenceCount||!Array.isArray(v.artifacts)||v.artifacts.length!==row.artifactCount||!number(v.todoCount,256)||v.todoCount!==row.todoCount)return;
 if(!v.references.every(r=>rec(r)&&keys(r,['status'],['doi','page','section'])&&['attached','missing','detached'].includes(String(r.status))&&(r.doi===undefined||text(r.doi,512))&&(r.page===undefined||number(r.page,4294967295)&&r.page>0)&&(r.section===undefined||text(r.section,512))&&(r.page===undefined||r.section===undefined))||!v.artifacts.every(safeRelative))return;
 const check=v.verification;if(check!==undefined&&(!rec(check)||!keys(check,['category','outcome','summary','referenceCount','artifactCount'])||!['literature_authenticity','citation_support','experiment_reproduction','code_reproduction'].includes(String(check.category))||!['supported','not_supported','inconclusive'].includes(String(check.outcome))||!text(check.summary,128)||!number(check.referenceCount,256)||check.referenceCount>row.referenceCount||!number(check.artifactCount,256)||check.artifactCount>row.artifactCount))return;
 return {...q,references:v.references as HandoffDetail['references'],artifacts:v.artifacts as string[],todoCount:v.todoCount,...(check?{verification:check as unknown as HandoffDetail['verification']}:{})};
}
