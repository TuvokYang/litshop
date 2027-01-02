import { decodeNativeLiteratureInspector, type NativeLiteratureInspector } from './native-inspector-contract';
import { decodeLibraryHostMessage, isItemRevision, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibraryItemSummary, type LibrarySnapshot } from '../../../../src/library-contracts.js';

/** Matches the existing feature/native-reader-host-bridge physical lane.
 * These identifiers are one-use owner references, NOT file paths, real
 * attachment IDs, source hashes or claims about physical availability. */
export type NativeReaderKind='pdf'|'publication'|'epub'|'rich_note';
export interface NativeReaderChoice {readonly handle:string;readonly title:string;readonly kind:NativeReaderKind}
export interface NativeReaderProjection {
 readonly owner:string;readonly viewRevision:number;readonly itemId:string;readonly itemRevision:string;
 readonly choices:readonly NativeReaderChoice[];readonly truncated:boolean;readonly defaultHandle?:string;readonly inspector?:NativeLiteratureInspector;
}
export interface NativeReaderOpen {
 readonly version:1;readonly type:'workbench.reader.intent';readonly requestId:number;
 readonly kind:'open_native_document';readonly itemId:string;readonly expectedRevision:string;
 readonly readerOwner:string;readonly readerViewRevision:number;readonly target:string;
}
export type NativeReaderEdge={version:1;type:'workbench.reader.ready'|'workbench.reader.clear'}|
 {version:1;type:'workbench.reader.result';requestId:number;outcome:'admitted'|'rejected'|'unavailable'};
type DetailReply=Extract<LibraryHostMessage,{type:'library.snapshot'}>;
const bytes=(value:string)=>new TextEncoder().encode(value).length;
const record=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).length===keys.length&&keys.every(k=>Object.hasOwn(x,k));
const revision=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>0;
const alias=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(x);
const kind=(x:unknown):x is NativeReaderKind=>x==='pdf'||x==='publication'||x==='epub'||x==='rich_note';
const title=(x:unknown):x is string=>typeof x==='string'&&!!x.trim()&&x!=='.'&&x!=='..'&&bytes(x)<=512&&!/[\\/\p{Cc}\p{Cs}]/u.test(x);
const itemSame=(a:LibraryItemSummary,b:LibraryItemSummary)=>a.id===b.id&&a.revision===b.revision&&a.title===b.title;

export function decodeNativeReaderEdge(raw:unknown):NativeReaderEdge|undefined {
 if(!record(raw)||raw.version!==1)return;
 if((raw.type==='workbench.reader.ready'||raw.type==='workbench.reader.clear')&&exact(raw,['version','type']))return {version:1,type:raw.type};
 if(raw.type==='workbench.reader.result'&&exact(raw,['version','type','requestId','outcome'])&&revision(raw.requestId)&&
 (raw.outcome==='admitted'||raw.outcome==='rejected'||raw.outcome==='unavailable'))return {version:1,type:raw.type,requestId:raw.requestId,outcome:raw.outcome};
}

/** Refuse source guesses; the selected row must exist in an already validated
 * exact owner list intent. "Attachment count" is never an identity. */
export function selectedReaderRow(snapshot:LibrarySnapshot,intent:LibraryIntent):LibraryItemSummary|undefined{
 const validated=decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot});
 if(!validated||validated.type!=='library.snapshot')return;
 const command=matchLibraryIntent(validated.snapshot,intent);
 if(command?.kind!=='select_item')return;
 return validated.snapshot.items.find(row=>row.id===command.itemId&&row.revision===command.expectedRevision);
}
function decodeProjection(value:unknown,base:LibrarySnapshot):NativeReaderProjection|undefined{
 const detail=base.detail;
 if(!detail||!record(value)||!exact(value,['owner','viewRevision','itemId','itemRevision','choices','truncated',...(Object.hasOwn(value,'defaultHandle')?['defaultHandle']:[])])||
 !alias(value.owner)||!revision(value.viewRevision)||value.itemId!==base.selectedItemId||value.itemId!==detail.summary.id||
 value.itemRevision!==detail.summary.revision||!isItemRevision(value.itemRevision)||typeof value.truncated!=='boolean'||
 !Array.isArray(value.choices)||value.choices.length>64||
 Object.hasOwn(value,'defaultHandle')&&(!alias(value.defaultHandle)||value.defaultHandle===value.owner)||
 value.choices.length===0&&value.defaultHandle===undefined||
 value.truncated&&(value.choices.length!==64||value.choices.length>=detail.attachments+detail.notes))return;
 const seen=new Set<string>(),choices:NativeReaderChoice[]=[];
 let notes=0,attachments=0;
 for(const choice of value.choices){
  if(!record(choice)||!exact(choice,['handle','title','kind'])||!alias(choice.handle)||choice.handle===value.owner||choice.handle===value.defaultHandle||seen.has(choice.handle)||!title(choice.title)||!kind(choice.kind))return;
  seen.add(choice.handle);choices.push(Object.freeze({handle:choice.handle,title:choice.title,kind:choice.kind}));
  if(choice.kind==='rich_note')notes++;else attachments++;
 }
 if(notes>detail.notes||attachments>detail.attachments)return;
 return Object.freeze({owner:value.owner,viewRevision:value.viewRevision,itemId:detail.summary.id,itemRevision:detail.summary.revision,choices:Object.freeze(choices),truncated:value.truncated,
  ...(alias(value.defaultHandle)?{defaultHandle:value.defaultHandle}:{})});
}
/** Unwrap only the exact private native selection reply. Reuse the current
 * ordinary Library decoder on the metadata part, leaving it just as strict:
 * ordinary HTTP messages still reject the unrecognized nativeReader field.
 * A malformed native affordance is stripped, not turned into an open.
 */
export function decodeNativeReaderReply(raw:unknown,row:LibraryItemSummary,requireSealed:boolean):{metadata:DetailReply;reader?:NativeReaderProjection}|undefined{
 if(!record(raw)||!exact(raw,['version','type','snapshot'])||raw.version!==1||raw.type!=='library.snapshot'||!record(raw.snapshot))return;
 try{if(bytes(JSON.stringify(raw.snapshot))>512*1024)return;}catch{return;}
 const {nativeReader,nativeInspector,...snapshot}=raw.snapshot;
 const message=decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot});
 if(message?.type!=='library.snapshot')return;
 const s=message.snapshot;
 if(s.mode!=='detail'||s.canSelect||s.canReviewMetadata||!s.detail||s.detail.editable||s.detail.manifestSha256||
 !itemSame(s.detail.summary,row)||s.selectedItemId!==row.id||requireSealed&&!s.detail.researchResult)return;
 const reader=decodeProjection(nativeReader,s);
 const inspector=reader?decodeNativeLiteratureInspector(nativeInspector,s):undefined;
 return {metadata:message,...(reader?{reader:inspector?Object.freeze({...reader,inspector}):reader}:{})};
}
/** A closed wire command minted from an exact presented choice only. */
export function nativeReaderOpen(reader:NativeReaderProjection,handle:string,requestId:number):NativeReaderOpen|undefined {
 if(!revision(requestId)||(reader.defaultHandle!==handle&&!reader.choices.some(c=>c.handle===handle)))return;
 return {version:1,type:'workbench.reader.intent',requestId,kind:'open_native_document',itemId:reader.itemId,
 expectedRevision:reader.itemRevision,readerOwner:reader.owner,readerViewRevision:reader.viewRevision,target:handle};
}
