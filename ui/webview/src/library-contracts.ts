// Read-only presentation of existing ItemSummary / ItemDetail RPC messages.
// UInt64 item revisions stay exact decimal strings across the Webview bridge.
import {validVerification,type VerificationSummary} from './research-evidence-presentation.js';
export type Locale='zh-CN'|'en-US';
export interface LibraryItemSummary {id:string;title:string;revision:string}
export const metadataFields=['title','creators','date','publication','itemType','doi','url','abstractText','tags','collections'] as const;
export type MetadataField=typeof metadataFields[number];
export interface EditableMetadata {title:string;creators:string[];tags:string[];collections:string[];doi?:string;date?:string;publication?:string;itemType?:string;url?:string;abstractText?:string}
export interface LibraryItemDetail {summary:LibraryItemSummary;creators:string[];doi?:string;date?:string;publication?:string;itemType?:string;attachments:number;notes:number;annotations:number;editable?:EditableMetadata;manifestSha256?:string;verification?:VerificationSummary}
export interface LibrarySnapshot {
  viewRevision:number;locale:Locale;mode:'detail'|'list_detail';items:LibraryItemSummary[];
  selectedItemId?:string;detail?:LibraryItemDetail;canSelect:boolean;canSearch:boolean;hasMore:boolean;query?:string;canReviewMetadata:boolean;
}
export type LibraryCommand=
  | {kind:'select_item';itemId:string;expectedRevision:string}
  | {kind:'search';query:string}
  | {kind:'load_more'}
  | {kind:'review_field';itemId:string;expectedRevision:string;expectedManifestSha256:string;field:MetadataField;action:'add'|'edit'};
export interface LibraryIntent {version:1;type:'library.intent';expectedViewRevision:number;requestId:string;command:LibraryCommand}
export interface LibraryHost {send(intent:LibraryIntent):void}
export type LibraryHostMessage={version:1;type:'library.snapshot';snapshot:LibrarySnapshot}|{version:1;type:'library.clear'};
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const uint=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const text=(x:unknown,max=65536):x is string=>typeof x==='string'&&!x.includes('\0')&&new TextEncoder().encode(x).length<=max;
const array=(x:unknown,limit:number,valid:(a:unknown)=>boolean):x is unknown[]=>Array.isArray(x)&&x.length<=limit&&x.every(valid);
const optional=(x:unknown,valid:(a:unknown)=>boolean)=>x===undefined||valid(x);
const bool=(x:unknown)=>typeof x==='boolean';
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(x)&&x!=='00000000-0000-0000-0000-000000000000';
const digest=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{64}$/.test(x);
export const isItemRevision=(x:unknown):x is string=>typeof x==='string'&&/^[1-9][0-9]{0,19}$/.test(x)&&BigInt(x)<=18446744073709551615n;
const summary=(x:unknown):x is LibraryItemSummary=>record(x)&&Object.keys(x).every(k=>['id','title','revision'].includes(k))&&uuid(x.id)&&text(x.title,8192)&&isItemRevision(x.revision);
const list=(x:unknown):x is string[]=>array(x,256,y=>text(y,8192));
const scalarKeys=['doi','date','publication','itemType'] as const;
const editable=(x:unknown):x is EditableMetadata=>record(x)&&Object.keys(x).every(k=>(metadataFields as readonly string[]).includes(k))&&text(x.title,8192)&&list(x.creators)&&list(x.tags)&&list(x.collections)&&[...scalarKeys,'url','abstractText'].every(k=>optional(x[k],y=>text(y)));
const sameStrings=(a:string[],b:string[])=>a.length===b.length&&a.every((s,i)=>s===b[i]);
const sameSummary=(a:LibraryItemSummary,b:LibraryItemSummary)=>a.id===b.id&&a.revision===b.revision&&a.title===b.title;
function detail(x:unknown):x is LibraryItemDetail{
 if(!record(x)||!Object.keys(x).every(k=>['summary','creators',...scalarKeys,'attachments','notes','annotations','editable','manifestSha256','verification'].includes(k))||!summary(x.summary)||!list(x.creators)||!scalarKeys.every(k=>optional(x[k],y=>text(y)))||!uint(x.attachments)||!uint(x.notes)||!uint(x.annotations)||!optional(x.editable,editable)||!optional(x.manifestSha256,digest))return false;
 const d=x as unknown as LibraryItemDetail;
 if(d.verification!==undefined&&!validVerification(d.verification,d.summary.revision,true))return false;
 return !d.editable||(digest(d.manifestSha256)&&d.editable.title===d.summary.title&&sameStrings(d.editable.creators,d.creators)&&scalarKeys.every(k=>d.editable![k]===d[k]));
}
const isLocale=(x:unknown)=>x==='zh-CN'||x==='en-US';
export function decodeLibraryHostMessage(value:unknown):LibraryHostMessage|undefined{
 if(!record(value)||value.version!==1)return undefined;
 if(value.type==='library.clear')return {version:1,type:'library.clear'};
 if(value.type!=='library.snapshot'||!record(value.snapshot))return undefined;
 const s=value.snapshot;
 if(!Object.keys(s).every(k=>['viewRevision','locale','mode','items','selectedItemId','detail','canSelect','canSearch','hasMore','query','canReviewMetadata'].includes(k)))return undefined;
 if(!uint(s.viewRevision)||s.viewRevision===0||!isLocale(s.locale)||(s.mode!=='detail'&&s.mode!=='list_detail')||!array(s.items,256,summary)||!optional(s.selectedItemId,uuid)||!optional(s.detail,detail)||!bool(s.canSelect)||!bool(s.canSearch)||!bool(s.hasMore)||!optional(s.query,y=>text(y,4096))||!bool(s.canReviewMetadata))return undefined;
 const typed=s as unknown as LibrarySnapshot;
 const items=new Map(typed.items.map(item=>[item.id,item]));if(items.size!==typed.items.length)return undefined;
 if(typed.mode==='detail'&&(typed.items.length||typed.canSelect||typed.canSearch||typed.hasMore))return undefined;
 if(typed.selectedItemId&&typed.mode==='list_detail'&&!items.has(typed.selectedItemId))return undefined;
 if(typed.detail){if(typed.detail.summary.id!==typed.selectedItemId)return undefined;const listed=items.get(typed.detail.summary.id);if(listed&&!sameSummary(listed,typed.detail.summary))return undefined;}
 if(typed.canReviewMetadata&&(!typed.detail?.editable||!digest(typed.detail.manifestSha256)))return undefined;
 const bytes=new TextEncoder().encode(JSON.stringify(typed)).length;if(bytes>512*1024)return undefined;
 return {version:1,type:'library.snapshot',snapshot:typed};
}
export type MetadataValue=string|string[];
function values(d:LibraryItemDetail,field:MetadataField):MetadataValue|undefined{
 switch(field){
 case 'title':return d.summary.title;
 case 'creators':return d.creators;
 case 'doi':case 'date':case 'publication':case 'itemType':return d[field];
 case 'url':case 'abstractText':case 'tags':case 'collections':return d.editable?.[field];
 }
}
const populated=(v:MetadataValue|undefined)=>Array.isArray(v)?v.some(s=>s.trim().length>0):typeof v==='string'&&v.trim().length>0;
export function metadataRows(d:LibraryItemDetail):{field:MetadataField;value:MetadataValue}[]{
 // Leaves unedited original values intact; only rendering hides blank fields.
 return metadataFields.flatMap(field=>{const value=values(d,field);return populated(value)?[{field,value:Array.isArray(value)?value.filter(v=>v.trim()):value!}]:[]});
}
export function writableFields(s:LibrarySnapshot):{field:MetadataField;action:'edit'|'add'}[]{
 if(!s.canReviewMetadata||!s.detail?.editable||!digest(s.detail.manifestSha256))return [];
 const detail=s.detail;
 return metadataFields.map(field=>({field,action:populated(detail.editable![field])||field==='title'?'edit':'add'}));
}
// This validates presentation-bound intent, not authority. Native host must
// re-fetch the exact ItemDetail, preserve unedited fields and route through
// existing owner-reviewed mutation/recovery RPC before any durable write.
export function matchLibraryIntent(s:LibrarySnapshot,raw:unknown):LibraryCommand|undefined{
 if(!record(raw)||raw.version!==1||raw.type!=='library.intent'||raw.expectedViewRevision!==s.viewRevision||typeof raw.requestId!=='string'||!/^[A-Za-z0-9_-]{1,128}$/.test(raw.requestId)||!record(raw.command))return undefined;
 const c=raw.command;
 if(c.kind==='select_item'&&s.mode==='list_detail'&&s.canSelect){const row=s.items.find(item=>item.id===c.itemId&&item.revision===c.expectedRevision);if(row)return {kind:c.kind,itemId:row.id,expectedRevision:row.revision};}
 if(c.kind==='search'&&s.mode==='list_detail'&&s.canSearch&&text(c.query,4096))return {kind:c.kind,query:c.query};
 if(c.kind==='load_more'&&s.mode==='list_detail'&&s.hasMore)return {kind:c.kind};
 if(c.kind==='review_field'&&s.detail&&s.selectedItemId===c.itemId&&s.detail.summary.id===c.itemId&&s.detail.summary.revision===c.expectedRevision&&s.detail.manifestSha256===c.expectedManifestSha256){
   const allowed=writableFields(s).find(f=>f.field===c.field&&f.action===c.action);
   if(allowed)return {kind:c.kind,itemId:s.detail.summary.id,expectedRevision:s.detail.summary.revision,expectedManifestSha256:s.detail.manifestSha256!,...allowed};
 }
 return undefined;
}

// Exact known aliases and full display labels from native
// crates/litshop-gui/src/i18n.rs::item_type_label + zh-CN/en-US resources.
// Never normalize, edit or guess an unknown stored type.
const itemTypeLabels=new Map<string,readonly [string,string]>([
 ['article-journal',['期刊论文','Journal article']],['journalArticle',['期刊论文','Journal article']],
 ['article',['文章','Article']],['article-magazine',['文章','Article']],['magazineArticle',['文章','Article']],
 ['paper-conference',['会议论文','Conference paper']],['conferencePaper',['会议论文','Conference paper']],
 ['book',['书籍','Book']],['chapter',['书籍章节','Book chapter']],['bookSection',['书籍章节','Book chapter']],
 ['thesis',['学位论文','Thesis']],['report',['报告','Report']],['researchResult',['研究成果','Research results']],
 ['webpage',['网页','Web page']],['webPage',['网页','Web page']],['dataset',['数据集','Dataset']],
 ['patent',['专利','Patent']],['manuscript',['手稿','Manuscript']],
 ['video',['视频','Video']],['motion_picture',['视频','Video']],['film',['视频','Video']],
 ['audio',['音频','Audio']],['song',['音频','Audio']],['document',['文档','Document']],
 ['', ['文献','Literature']],
]);
export function displayItemType(raw:string,locale:Locale):string{
 const labels=itemTypeLabels.get(raw);return labels?labels[locale==='zh-CN'?0:1]:raw;
}
