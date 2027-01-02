// Read-only presentation of existing ItemSummary / ItemDetail RPC messages.
// UInt64 item revisions stay exact decimal strings across the Webview bridge.
import {validVerification,type VerificationSummary} from './research-evidence-presentation.js';
export type Locale='zh-CN'|'en-US';
export interface LibraryItemSummary {id:string;title:string;revision:string}
export const metadataFields=['title','creators','date','publication','itemType','doi','url','abstractText','tags','collections'] as const;
export type MetadataField=typeof metadataFields[number];
export interface EditableMetadata {title:string;creators:string[];tags:string[];collections:string[];doi?:string;date?:string;publication?:string;itemType?:string;url?:string;abstractText?:string}
export const resultFileRoles=['final_report','source','script','dependency_manifest','input','output','evidence'] as const;
export type ResultFileRole=typeof resultFileRoles[number];
export interface SealedResearchResultSummary {
 itemRevision:string;completedTasks:number;invalidatedTasks:number;doneTodos:number;invalidatedTodos:number;pendingTodos:number;runningTodos:number;
 fileRoles:{role:ResultFileRole;count:number}[];attachedRefs:number;missingRefs:number;detachedRefs:number;referenceVersions:number;remoteWorkspaceSnapshotRecorded:boolean;
 residentService?:{status:'pending'|'cancelled'|'interrupted'|'failed';attemptCount:string;reservedBeforeFirstLaunch:boolean};
}
export interface LibraryItemDetail {summary:LibraryItemSummary;creators:string[];doi?:string;date?:string;publication?:string;itemType?:string;attachments:number;notes:number;annotations:number;editable?:EditableMetadata;manifestSha256?:string;verification?:VerificationSummary;researchResult?:SealedResearchResultSummary}
/** Present only after a trusted native owner has issued exact attachment
 * choices for these selected-library coordinates. These opaque handles are
 * admission references, not paths, attachment IDs or proof by themselves. */
export interface NativeLibraryReader {
  owner:string;viewRevision:number;itemId:string;itemRevision:string;
  choices:{handle:string;title:string;kind:'pdf'|'publication'|'epub'|'rich_note'}[];
  defaultHandle?:string;
  truncated:boolean;
}
export interface LibrarySnapshot {
  viewRevision:number;locale:Locale;mode:'detail'|'list_detail';items:LibraryItemSummary[];
  selectedItemId?:string;detail?:LibraryItemDetail;canSelect:boolean;canSearch:boolean;hasMore:boolean;query?:string;canReviewMetadata:boolean;resultListing?:true;pageListing?:true;nativeReader?:NativeLibraryReader;
}
export type LibraryCommand=
  | {kind:'select_item';itemId:string;expectedRevision:string}
  | {kind:'search';query:string}
  | {kind:'load_more'}
  | {kind:'open_native_document';itemId:string;expectedRevision:string;readerOwner:string;readerViewRevision:number;target:string}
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
const readerAlias=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(x);
const digest=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{64}$/.test(x);
export const isItemRevision=(x:unknown):x is string=>typeof x==='string'&&/^[1-9][0-9]{0,19}$/.test(x)&&BigInt(x)<=18446744073709551615n;
const unsignedDecimal=(x:unknown):x is string=>x==='0'||isItemRevision(x);
/** Same bounded counts as the native sealed-result projection. No display
 * identity, file path, hash or claim body can enter this closed DTO. */
export function validResearchResult(x:unknown,revision:string,attachments:number):x is SealedResearchResultSummary{
 if(!record(x)||!Object.keys(x).every(k=>['itemRevision','completedTasks','invalidatedTasks','doneTodos','invalidatedTodos','pendingTodos','runningTodos','fileRoles','attachedRefs','missingRefs','detachedRefs','referenceVersions','remoteWorkspaceSnapshotRecorded','residentService'].includes(k))||!isItemRevision(x.itemRevision)||x.itemRevision!==revision||BigInt(x.itemRevision)<=1n||!bool(x.remoteWorkspaceSnapshotRecorded)||!Array.isArray(x.fileRoles)||x.fileRoles.length>7)return false;
 const r=x as unknown as SealedResearchResultSummary,n=[r.completedTasks,r.invalidatedTasks,r.doneTodos,r.invalidatedTodos,r.pendingTodos,r.runningTodos,r.attachedRefs,r.missingRefs,r.detachedRefs,r.referenceVersions];
 if(n.some(v=>!uint(v)||v>16384)||r.completedTasks===0||r.completedTasks+r.invalidatedTasks+(r.residentService?1:0)>4096||r.doneTodos+r.invalidatedTodos+r.pendingTodos+r.runningTodos>16384||((r.pendingTodos>0||r.runningTodos>0)&&r.invalidatedTasks===0))return false;
 const refs=r.attachedRefs+r.missingRefs+r.detachedRefs;if(refs>4096||r.referenceVersions<refs||(refs===0&&r.referenceVersions!==0))return false;
 let last=-1,files=0,finalReport=0;for(const f of r.fileRoles){if(!record(f)||Object.keys(f).some(k=>!['role','count'].includes(k))||!uint(f.count)||f.count<1||f.count>128)return false;const index=resultFileRoles.indexOf(f.role);if(index<=last)return false;last=index;files+=f.count;if(f.role==='final_report')finalReport=f.count;}
 if(!uint(attachments)||files!==attachments||files>128||finalReport!==1)return false;
 const service=r.residentService;
 if(service!==undefined){if(!record(service)||Object.keys(service).some(k=>!['status','attemptCount','reservedBeforeFirstLaunch'].includes(k))||!['pending','cancelled','interrupted','failed'].includes(service.status)||!unsignedDecimal(service.attemptCount)||!bool(service.reservedBeforeFirstLaunch)||service.reservedBeforeFirstLaunch&&(service.status!=='pending'||service.attemptCount!=='0')||(['interrupted','failed'].includes(service.status)&&service.attemptCount==='0'))return false;}
 return true;
}
const summary=(x:unknown):x is LibraryItemSummary=>record(x)&&Object.keys(x).every(k=>['id','title','revision'].includes(k))&&uuid(x.id)&&text(x.title,8192)&&isItemRevision(x.revision);
const list=(x:unknown):x is string[]=>array(x,256,y=>text(y,8192));
const scalarKeys=['doi','date','publication','itemType'] as const;
const editable=(x:unknown):x is EditableMetadata=>record(x)&&Object.keys(x).every(k=>(metadataFields as readonly string[]).includes(k))&&text(x.title,8192)&&list(x.creators)&&list(x.tags)&&list(x.collections)&&[...scalarKeys,'url','abstractText'].every(k=>optional(x[k],y=>text(y)));
const sameStrings=(a:string[],b:string[])=>a.length===b.length&&a.every((s,i)=>s===b[i]);
const sameSummary=(a:LibraryItemSummary,b:LibraryItemSummary)=>a.id===b.id&&a.revision===b.revision&&a.title===b.title;
function detail(x:unknown):x is LibraryItemDetail{
 if(!record(x)||!Object.keys(x).every(k=>['summary','creators',...scalarKeys,'attachments','notes','annotations','editable','manifestSha256','verification','researchResult'].includes(k))||!summary(x.summary)||!list(x.creators)||!scalarKeys.every(k=>optional(x[k],y=>text(y)))||!uint(x.attachments)||!uint(x.notes)||!uint(x.annotations)||!optional(x.editable,editable)||!optional(x.manifestSha256,digest))return false;
 const d=x as unknown as LibraryItemDetail;
 if(d.verification!==undefined&&!validVerification(d.verification,d.summary.revision,true))return false;
 if(d.researchResult!==undefined&&(!validResearchResult(d.researchResult,d.summary.revision,d.attachments)||d.itemType!=='researchResult'||d.editable!==undefined||d.manifestSha256!==undefined||d.notes!==0||d.annotations!==0||d.verification!==undefined))return false;
 return !d.editable||(digest(d.manifestSha256)&&d.editable.title===d.summary.title&&sameStrings(d.editable.creators,d.creators)&&scalarKeys.every(k=>d.editable![k]===d[k]));
}
function validNativeReader(x:unknown,s:LibrarySnapshot):x is NativeLibraryReader{
 // A native-only affordance is scoped to one actual selected item. The
 // host must revalidate its physical owner and source; this is merely the
 // closed presentation contract. A detail-only reply may carry this
 // transport projection into the enclosing list-detail host; only that
 // actual visible list-detail can issue an open. Never derive from count.
 if(!record(x)||Object.keys(x).some(k=>!['owner','viewRevision','itemId','itemRevision','choices','truncated','defaultHandle'].includes(k))
  ||s.mode==='list_detail'&&!s.canSelect||!s.detail||!s.selectedItemId||s.canReviewMetadata||s.detail.editable!==undefined||s.detail.manifestSha256!==undefined
  ||!readerAlias(x.owner)||!uint(x.viewRevision)||x.viewRevision===0
  ||x.itemId!==s.selectedItemId||x.itemId!==s.detail.summary.id||x.itemRevision!==s.detail.summary.revision
  ||!bool(x.truncated)||!Array.isArray(x.choices)||x.choices.length>64
  ||Object.hasOwn(x,'defaultHandle')&&(!readerAlias(x.defaultHandle)||x.defaultHandle===x.owner)
  ||x.choices.length===0&&x.defaultHandle===undefined
  ||x.truncated&&(x.choices.length!==64||x.choices.length>=s.detail.attachments+s.detail.notes))return false;
 const seen=new Set<string>(),defaultHandle=x.defaultHandle;
 let notes=0,attachments=0;
 for(const choice of x.choices){
  if(!record(choice)||Object.keys(choice).some(k=>!['handle','title','kind'].includes(k))
   ||!readerAlias(choice.handle)||choice.handle===x.owner||choice.handle===defaultHandle||seen.has(choice.handle)
   ||!text(choice.title,512)||!choice.title.trim()||choice.title==='.'||choice.title==='..'||/[\\/\p{Cc}\p{Cs}]/u.test(choice.title)
   ||!['pdf','publication','epub','rich_note'].includes(choice.kind as string))return false;
  seen.add(choice.handle);
  if(choice.kind==='rich_note')notes++;else attachments++;
 }
 return notes<=s.detail.notes&&attachments<=s.detail.attachments;
}
const isLocale=(x:unknown)=>x==='zh-CN'||x==='en-US';
export function decodeLibraryHostMessage(value:unknown,allowNativeReader=false):LibraryHostMessage|undefined{
 if(!record(value)||value.version!==1)return undefined;
 if(value.type==='library.clear')return {version:1,type:'library.clear'};
 if(value.type!=='library.snapshot'||!record(value.snapshot))return undefined;
 const s=value.snapshot;
 if(!Object.keys(s).every(k=>['viewRevision','locale','mode','items','selectedItemId','detail','canSelect','canSearch','hasMore','query','canReviewMetadata','resultListing','pageListing','nativeReader'].includes(k)))return undefined;
 if(!uint(s.viewRevision)||s.viewRevision===0||!isLocale(s.locale)||(s.mode!=='detail'&&s.mode!=='list_detail')||!array(s.items,256,summary)||!optional(s.selectedItemId,uuid)||!optional(s.detail,detail)||!bool(s.canSelect)||!bool(s.canSearch)||!bool(s.hasMore)||!optional(s.query,y=>text(y,4096))||!bool(s.canReviewMetadata))return undefined;
 const typed=s as unknown as LibrarySnapshot;
 if(s.pageListing!==undefined&&(s.pageListing!==true||typed.mode!=='list_detail'||typed.resultListing||typed.canReviewMetadata||typed.query!==undefined&&!typed.canSearch))return undefined;
 if(s.resultListing!==undefined&&(s.resultListing!==true||typed.mode!=='list_detail'||typed.canSearch||typed.canReviewMetadata||typed.detail&&!typed.detail.researchResult||typed.items.some(i=>BigInt(i.revision)<=1n)))return undefined;
 const items=new Map(typed.items.map(item=>[item.id,item]));if(items.size!==typed.items.length)return undefined;
 if(typed.mode==='detail'&&(typed.items.length||typed.canSelect||typed.canSearch||typed.hasMore))return undefined;
 if(typed.selectedItemId&&typed.mode==='list_detail'&&!items.has(typed.selectedItemId))return undefined;
 if(typed.detail){if(typed.detail.summary.id!==typed.selectedItemId)return undefined;const listed=items.get(typed.detail.summary.id);if(listed&&!sameSummary(listed,typed.detail.summary))return undefined;}
 if(typed.canReviewMetadata&&(!typed.detail?.editable||!digest(typed.detail.manifestSha256)))return undefined;
 if(Object.hasOwn(s,'nativeReader')&&(!allowNativeReader||!validNativeReader(typed.nativeReader,typed)))return undefined;
 const bytes=new TextEncoder().encode(JSON.stringify(typed)).length;if(bytes>512*1024)return undefined;
 return {version:1,type:'library.snapshot',snapshot:typed};
}
/** Human-readable sealed metadata only. Publication state does not prove
 * current source availability, payload integrity or scientific assessment. */
export function researchResultRows(r:SealedResearchResultSummary,locale:Locale):{label:string;value:string}[]{
 const t=(zh:string,en:string)=>locale==='zh-CN'?zh:en;
 const roles:Record<ResultFileRole,string>={final_report:t('最终报告','Final report'),source:t('源文件','Source'),script:t('脚本','Script'),dependency_manifest:t('依赖清单','Dependencies'),input:t('输入','Input'),output:t('输出','Output'),evidence:t('证据','Evidence')};
 const rows=[{label:t('普通任务','Ordinary tasks'),value:t('完成 ','Completed ')+r.completedTasks+' · '+t('失效 ','Invalidated ')+r.invalidatedTasks}];
 const service=r.residentService;if(service){
  const status=service.reservedBeforeFirstLaunch?t('已预留，未启动','Reserved, not started'):({pending:t('待启动','Pending'),cancelled:t('已取消','Cancelled'),interrupted:t('已中断','Interrupted'),failed:t('失败','Failed')})[service.status];
  rows.push({label:t('常驻校验器','Resident verifier'),value:status+' · '+t('执行尝试 ','Attempts ')+service.attemptCount+'\n'+t('保留服务状态，不计普通成果完成，不代表科学验证通过。','Retained service state; not a completed ordinary deliverable or scientific validation.')});
 }
 rows.push({label:t('事项','Checklist'),value:[t('完成 ','Done ')+r.doneTodos,t('失效 ','Invalidated ')+r.invalidatedTodos,...(r.pendingTodos?[t('待处理 ','Pending ')+r.pendingTodos]:[]),...(r.runningTodos?[t('未结束运行记录 ','Unfinished running records ')+r.runningTodos]:[])].join(' · ')});
 rows.push({label:t('关联文献','References'),value:[t('关联 ','Attached ')+r.attachedRefs,t('失联 ','Missing ')+r.missingRefs,t('脱离 ','Detached ')+r.detachedRefs,t('历史版本 ','Historical versions ')+r.referenceVersions].join(' · ')});
 rows.push({label:t('工作区','Workspace'),value:t('仅封存选定文件；其他工作区状态未知。','Only selected files were archived; remaining workspace state is unknown.')});
 rows.push({label:t('文件角色','File roles'),value:r.fileRoles.map(f=>roles[f.role]+' '+f.count).join(' · ')});
 rows.push({label:t('远程快照','Remote snapshot'),value:r.remoteWorkspaceSnapshotRecorded?t('归档记录有快照指针，不表示当前可用。','A snapshot pointer was recorded; current availability is unknown.'):t('未记录远程快照指针。','No remote snapshot pointer recorded.')});
 return rows;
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
export function matchLibraryIntent(s:LibrarySnapshot,raw:unknown,allowNativeReader=false):LibraryCommand|undefined{
 if(!record(raw)||raw.version!==1||raw.type!=='library.intent'||raw.expectedViewRevision!==s.viewRevision||typeof raw.requestId!=='string'||!/^[A-Za-z0-9_-]{1,128}$/.test(raw.requestId)||!record(raw.command))return undefined;
 const c=raw.command;
 if(c.kind==='select_item'&&s.mode==='list_detail'&&s.canSelect){const row=s.items.find(item=>item.id===c.itemId&&item.revision===c.expectedRevision);if(row)return {kind:c.kind,itemId:row.id,expectedRevision:row.revision};}
 if(c.kind==='search'&&s.mode==='list_detail'&&s.canSearch&&text(c.query,4096))return {kind:c.kind,query:c.query};
 if(c.kind==='load_more'&&s.mode==='list_detail'&&s.hasMore)return {kind:c.kind};
 if(allowNativeReader&&c.kind==='open_native_document'&&s.mode==='list_detail'&&s.canSelect&&s.nativeReader&&validNativeReader(s.nativeReader,s)){
  // Unlike legacy display-only intents, this owner command rejects every
  // extra field. The independent native host must again check the exact
  // held row, one-use aliases and physical child conceal before admission.
  const r=s.nativeReader;
  if(Object.keys(raw).some(k=>!['version','type','expectedViewRevision','requestId','command'].includes(k))
    ||Object.keys(c).some(k=>!['kind','itemId','expectedRevision','readerOwner','readerViewRevision','target'].includes(k))
    ||c.itemId!==r.itemId||c.expectedRevision!==r.itemRevision||c.readerOwner!==r.owner||c.readerViewRevision!==r.viewRevision)return undefined;
  const choice=r.choices.find(row=>row.handle===c.target);
  if(choice||r.defaultHandle!==undefined&&c.target===r.defaultHandle)return {kind:c.kind,itemId:r.itemId,expectedRevision:r.itemRevision,readerOwner:r.owner,readerViewRevision:r.viewRevision,target:choice?.handle??r.defaultHandle!};
 }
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
