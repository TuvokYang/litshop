import type { LibrarySnapshot } from '../../../../src/library-contracts.js';
export interface SavedReaderMessage {readonly role:'user'|'assistant';readonly text:string;readonly createdAtMs:string}
export interface SavedReaderRecord {readonly selection:string;readonly source?:string;readonly sourceVersion:string;readonly messages:readonly SavedReaderMessage[];readonly partial:boolean}
export interface SavedLiteratureNote {readonly text:string;readonly partial:boolean}
interface Section<T>{readonly rows:readonly T[];readonly partial:boolean}
export interface NativeLiteratureInspector {
 readonly itemId:string;readonly itemRevision:string;readonly viewRevision:number;
 readonly summary:Section<SavedReaderRecord>;readonly dialogue:Section<SavedReaderRecord>;readonly notes:Section<SavedLiteratureNote>;
}
const object=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const text=(x:unknown,max:number):x is string=>typeof x==='string'&&!x.includes('\0')&&new TextEncoder().encode(x).length<=max;
const decimal=(x:unknown,nonzero=false):x is string=>typeof x==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(x)&&BigInt(x)<=18446744073709551615n&&(!nonzero||x!=='0');
const source=(x:unknown):x is string=>text(x,512)&&!!x.trim()&&x!=='.'&&x!=='..'&&!/[\\/\p{Cc}]/u.test(x);
function section<T>(raw:unknown,row:(v:unknown)=>v is T):raw is Section<T>{
 return object(raw)&&exact(raw,['rows','partial'])&&typeof raw.partial==='boolean'&&Array.isArray(raw.rows)&&raw.rows.length<=12&&
  raw.rows.every(row)&&new TextEncoder().encode(JSON.stringify(raw)).length<=49*1024;
}
function message(v:unknown):v is SavedReaderMessage{
 return object(v)&&exact(v,['role','text','createdAtMs'])&&(v.role==='user'||v.role==='assistant')&&text(v.text,4096)&&decimal(v.createdAtMs);
}
function record(v:unknown):v is SavedReaderRecord{
 return object(v)&&exact(v,['selection','sourceVersion','messages','partial'],['source'])&&text(v.selection,2048)&&decimal(v.sourceVersion,true)&&
  (v.source===undefined||source(v.source))&&typeof v.partial==='boolean'&&Array.isArray(v.messages)&&v.messages.length>0&&v.messages.length<=16&&v.messages.every(message);
}
function note(v:unknown):v is SavedLiteratureNote{return object(v)&&exact(v,['text','partial'])&&text(v.text,16384)&&typeof v.partial==='boolean'}
/** Outer caller must also hold the current native selected-row owner ticket.
 * This is not a public Library DTO or permission to read another record. */
export function decodeNativeLiteratureInspector(raw:unknown,base:LibrarySnapshot):NativeLiteratureInspector|undefined{
 if(!base.detail||!object(raw)||!exact(raw,['itemId','itemRevision','viewRevision','summary','dialogue','notes'])||
  raw.itemId!==base.selectedItemId||raw.itemId!==base.detail.summary.id||raw.itemRevision!==base.detail.summary.revision||raw.viewRevision!==base.viewRevision||
  !section(raw.summary,record)||!section(raw.dialogue,record)||!section(raw.notes,note)||
  raw.summary.rows.length+raw.dialogue.rows.length+raw.notes.rows.length>base.detail.notes)return;
 return Object.freeze({itemId:raw.itemId,itemRevision:raw.itemRevision,viewRevision:raw.viewRevision,
  summary:raw.summary,dialogue:raw.dialogue,notes:raw.notes}) as NativeLiteratureInspector;
}
