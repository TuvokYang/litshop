/** Archived Quick Assistant presentation only; no live intent, RPC token,
 * physical path, chat UUID, raw artifact ID or provider data on this wire. */
export type QuickHistoryOutcome='completed'|'cancelled'|'interrupted'|'failed'|'closed';
export type QuickHistoryRow={key:string;title:string;messageCount:number;outcome:QuickHistoryOutcome};
export type QuickHistoryState={version:1;type:'quickAssistant.archive';revision:number;phase:'list'|'detail'|'unavailable';rows:QuickHistoryRow[];more:boolean;title?:string;outcome?:QuickHistoryOutcome;messages?:{role:'user'|'assistant';text:string;continues:boolean}[];artifacts?:{name:string;bytes:number}[]};
export type QuickHistoryIntent={version:1;type:'quickAssistant.archiveIntent';revision:number;operation:'open'|'more'|'back';key?:string};
const record=(v:unknown):v is Record<string,unknown>=>typeof v==='object'&&v!==null&&!Array.isArray(v);
const keys=(v:Record<string,unknown>,expect:string[],optional:string[]=[])=>expect.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>expect.includes(k)||optional.includes(k));
const key=(v:unknown):v is string=>typeof v==='string'&&/^[a-zA-Z0-9_-]{16,96}$/.test(v);
const count=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const outcomes:QuickHistoryOutcome[]=['completed','cancelled','interrupted','failed','closed'];
const outcome=(v:unknown):v is QuickHistoryOutcome=>typeof v==='string'&&outcomes.includes(v as QuickHistoryOutcome);
const text=(v:unknown,max:number):v is string=>typeof v==='string'&&new TextEncoder().encode(v).byteLength<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(v);
export function decodeQuickHistoryIntent(v:unknown):QuickHistoryIntent|undefined{
 if(!record(v)||!keys(v,['version','type','revision','operation'],['key'])||v.version!==1||v.type!=='quickAssistant.archiveIntent'||!count(v.revision)||v.revision===0)return;
 const base={version:1 as const,type:'quickAssistant.archiveIntent' as const,revision:v.revision};
 if(v.operation==='open'&&key(v.key))return {...base,operation:'open',key:v.key};
 if((v.operation==='back'||v.operation==='more')&&!Object.hasOwn(v,'key'))return {...base,operation:v.operation};
}
export function decodeQuickHistoryState(v:unknown):QuickHistoryState|undefined{
 if(!record(v)||!keys(v,['version','type','revision','phase','rows','more'],['title','outcome','messages','artifacts'])||v.version!==1||v.type!=='quickAssistant.archive'||!count(v.revision)||v.revision===0||!Array.isArray(v.rows)||v.rows.length>32||typeof v.more!=='boolean')return;
 const base={version:1 as const,type:'quickAssistant.archive' as const,revision:v.revision};const rows:QuickHistoryRow[]=[];
 for(const r of v.rows){if(!record(r)||!keys(r,['key','title','messageCount','outcome'])||!key(r.key)||!text(r.title,4096)||!count(r.messageCount)||!outcome(r.outcome)||rows.some(x=>x.key===r.key))return;rows.push({key:r.key,title:r.title,messageCount:r.messageCount,outcome:r.outcome});}
 if(v.phase==='list'||v.phase==='unavailable'){
  if(['title','outcome','messages','artifacts'].some(k=>Object.hasOwn(v,k))||v.phase==='unavailable'&&(rows.length>0||v.more))return;
  return {...base,phase:v.phase,rows,more:v.more};
 }
 if(v.phase!=='detail'||rows.length||!text(v.title,4096)||!outcome(v.outcome)||!Array.isArray(v.messages)||v.messages.length>32||!Array.isArray(v.artifacts)||v.artifacts.length>64)return;
 const messages:NonNullable<QuickHistoryState['messages']>=[],artifacts:NonNullable<QuickHistoryState['artifacts']>=[];let total=0;
 for(const m of v.messages){if(!record(m)||!keys(m,['role','text','continues'])||(m.role!=='user'&&m.role!=='assistant')||!text(m.text,32768)||typeof m.continues!=='boolean'||(total+=new TextEncoder().encode(m.text).byteLength)>128*1024)return;messages.push({role:m.role,text:m.text,continues:m.continues});}
 for(const a of v.artifacts){if(!record(a)||!keys(a,['name','bytes'])||!text(a.name,1024)||!a.name||/[\\/]/.test(a.name)||!count(a.bytes)||a.bytes>16*1024*1024)return;artifacts.push({name:a.name,bytes:a.bytes});}
 return {...base,phase:'detail',rows,more:v.more,title:v.title,outcome:v.outcome,messages,artifacts};
}
