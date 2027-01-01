// Evidence display DTO: no authorization, raw quotation, transcript, actor
// identity or model profile. All pages match the exact held research view.
export type BibliographyState='pending_record'|'claimed_unconfirmed'|'metadata_match'|'conflict'|'insufficient_evidence';
export type OriginalState='not_established'|'limited_html_integrity'|'integrity_conflict';
export interface VerificationSummary{unitRevision:string;bibliography:BibliographyState;original:OriginalState;officialReceipts:number;htmlOriginals:number;updatedMs?:number}
export interface ReferenceEvidence{referenceId:string;referenceGeneration:string;unitId:string;unitRevision:string;title:string;doi?:string;association:'attached_exact'|'missing'|'detached'|'exact_unavailable';verification?:VerificationSummary;claimCount:number}
export interface ClaimEvidence{sequence:string;revision:string;projectGeneration:string;referenceId:string;unitId:string;unitRevision:string;sourceTitle?:string;sourceDoi?:string;locator:{kind:'plaintext';attachmentVersion:string;offset:string;length:number}|{kind:'pdf';attachmentVersion:string;page:number};sourceAvailability:'current_exact_manifest'|'historical_locator_metadata_only'|'unresolved';claimPreview?:string;state:'assessed'|'unassessed';grade?:'supported'|'partial'|'contradicted'|'insufficient'|'unassessed';reasonPreview?:string;unavailable?:'source_unavailable'|'owner_cancelled'|'dispatch_uncertain'|'invalid_reply';observedTurn?:string}
export interface EvidenceQuery{projectId:string;generation:string;viewRevision:number;selection:'references'|'claims';offset:number}
export type EvidencePage=EvidenceQuery&{total:number;nextOffset?:number}&({selection:'references';rows:ReferenceEvidence[]}|{selection:'claims';rows:ClaimEvidence[]});
const rec=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const rev=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
const integer=(v:unknown,max:number):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0&&v<=max;
const text=(v:unknown,n:number):v is string=>typeof v==='string'&&Array.from(v).length<=n&&!/[\u0000-\u001f\u007f-\u009f\uD800-\uDFFF]/u.test(v);
// Mirror the host metadata-only boundary for an untrusted presentation
// message. A path is not an evidence locator; exact page/byte coordinates
// are represented only by the typed locator structure.
function containsLocalLocator(v:string){
 const lower=v.toLowerCase();if(["file://","$home/","$home\\","${home}/","%userprofile%","$env:userprofile","\\\\?\\","\\\\.\\"].some(x=>lower.includes(x)))return true;
 for(const token of v.split(/[\s"'<>()[\]{},;=`：“”‘’（），；【】]/u)){
  let candidate=token.replace(/^[:!?]+/,'');
  while(candidate){if(/^https?:\/\//i.test(candidate))break;
   if(/^[a-z]:[\/\\]/i.test(candidate)||/^~[\/\\]/.test(candidate)||/^\/+[\p{L}\p{N}._~\-]/u.test(candidate)||candidate.startsWith('\\\\'))return true;
   const colon=candidate.indexOf(':');if(colon<0)break;candidate=candidate.slice(colon+1);
  }
 }
 return false;
}
const prose=(v:unknown,n:number):v is string=>text(v,n)&&!containsLocalLocator(v);
const doi=(v:unknown):v is string=>text(v,512)&&/^10\.\d{4,9}\/\S+$/u.test(v)&&new TextEncoder().encode(v).length<=512;
const opt=(v:unknown,vf:(x:unknown)=>boolean)=>v===undefined||vf(v);
const one=(v:unknown,items:readonly string[])=>typeof v==='string'&&items.includes(v);
export function validVerification(v:unknown,revision:string,local:boolean):v is VerificationSummary{
 return rec(v)&&keys(v,['unitRevision','bibliography','original','officialReceipts','htmlOriginals'],['updatedMs'])&&rev(v.unitRevision)&&v.unitRevision===revision
 &&one(v.bibliography,['pending_record','claimed_unconfirmed','metadata_match','conflict','insufficient_evidence'])&&one(v.original,['not_established','limited_html_integrity','integrity_conflict'])
 &&integer(v.officialReceipts,128)&&integer(v.htmlOriginals,128)&&(v.bibliography!=='metadata_match'||v.officialReceipts>0)&&(v.original!=='limited_html_integrity'||v.htmlOriginals>0)
 &&(!local||v.updatedMs!==undefined)&&opt(v.updatedMs,x=>integer(x,8.64e15)&&x>0);
}
export function decodeEvidenceQuery(v:unknown):EvidenceQuery|undefined{
 if(!rec(v)||!keys(v,['projectId','generation','viewRevision','selection','offset'])||!uuid(v.projectId)||!rev(v.generation)||!integer(v.viewRevision,Number.MAX_SAFE_INTEGER)||v.viewRevision===0||!one(v.selection,['references','claims'])||!integer(v.offset,0xffffffff))return;
 return v as unknown as EvidenceQuery;
}
const verification=(v:Record<string,unknown>,revision:string)=>opt(v.verification,x=>validVerification(x,revision,false));
function reference(v:unknown,q:EvidenceQuery):v is ReferenceEvidence{
 return rec(v)&&keys(v,['referenceId','referenceGeneration','unitId','unitRevision','title','association','claimCount'],['doi','verification'])&&uuid(v.referenceId)&&rev(v.referenceGeneration)&&BigInt(v.referenceGeneration)<=BigInt(q.generation)&&uuid(v.unitId)&&rev(v.unitRevision)&&prose(v.title,256)&&opt(v.doi,doi)
 &&one(v.association,['attached_exact','missing','detached','exact_unavailable'])&&integer(v.claimCount,1024)&&(v.verification===undefined||v.association==='attached_exact'&&verification(v,v.unitRevision));
}
function claim(v:unknown,q:EvidenceQuery):v is ClaimEvidence{
 if(!rec(v)||!keys(v,['sequence','revision','projectGeneration','referenceId','unitId','unitRevision','locator','sourceAvailability','state'],['sourceTitle','sourceDoi','claimPreview','grade','reasonPreview','unavailable','observedTurn'])||!rev(v.sequence)||!rev(v.revision)||BigInt(v.revision)<BigInt(v.sequence)||BigInt(v.revision)>BigInt(q.viewRevision)||!rev(v.projectGeneration)||BigInt(v.projectGeneration)>BigInt(q.generation)||!uuid(v.referenceId)||!uuid(v.unitId)||!rev(v.unitRevision)||!opt(v.sourceTitle,x=>prose(x,256))||!opt(v.sourceDoi,doi)||!opt(v.claimPreview,x=>prose(x,128))
 ||!one(v.sourceAvailability,['current_exact_manifest','historical_locator_metadata_only','unresolved'])||!one(v.state,['assessed','unassessed']))return false;
 const loc=v.locator;if(!rec(loc)||!rev(loc.attachmentVersion))return false;
 if(loc.kind==='plaintext'){if(!keys(loc,['kind','attachmentVersion','offset','length'])||!(loc.offset==='0'||rev(loc.offset))||!integer(loc.length,16384)||loc.length===0||BigInt(loc.offset as string)+BigInt(loc.length)>18446744073709551615n)return false;}
 else if(loc.kind==='pdf'){if(!keys(loc,['kind','attachmentVersion','page'])||!integer(loc.page,0xffffffff)||loc.page===0)return false;}else return false;
 if(v.state==='assessed')return one(v.grade,['supported','partial','contradicted','insufficient','unassessed'])&&rev(v.observedTurn)&&opt(v.reasonPreview,x=>prose(x,128))&&v.unavailable===undefined;
 return v.grade===undefined&&v.observedTurn===undefined&&v.reasonPreview===undefined&&opt(v.unavailable,x=>one(x,['source_unavailable','owner_cancelled','dispatch_uncertain','invalid_reply']));
}
export function decodeEvidencePage(raw:unknown,q:EvidenceQuery):EvidencePage|undefined{
 if(!rec(raw)||!keys(raw,['projectId','generation','viewRevision','selection','offset','total','rows'],['nextOffset'])||raw.projectId!==q.projectId||raw.generation!==q.generation||raw.viewRevision!==q.viewRevision||raw.selection!==q.selection||raw.offset!==q.offset||!integer(raw.total,0xffffffff)||!Array.isArray(raw.rows)||raw.rows.length>16||q.offset>raw.total)return;
 const end=q.offset+raw.rows.length;if(end>raw.total||raw.nextOffset!==(end<raw.total?end:undefined)||(end<raw.total&&raw.rows.length!==16))return;
 if(q.selection==='references'){if(!raw.rows.every(v=>reference(v,q))||new Set(raw.rows.map(v=>(v as ReferenceEvidence).referenceId)).size!==raw.rows.length)return;}
 else if(!raw.rows.every(v=>claim(v,q))||raw.rows.some((v,i,a)=>i>0&&BigInt((a[i-1] as ClaimEvidence).sequence)>=BigInt((v as ClaimEvidence).sequence)))return;
 return raw as unknown as EvidencePage;
}
export function verificationLabels(v:VerificationSummary,locale:'zh-CN'|'en-US'){
 const i=locale==='zh-CN'?0:1,b:Record<BibliographyState,readonly [string,string]>={pending_record:['待校验记录','Pending record'],claimed_unconfirmed:['已领取，运行未核验','Claimed; live state unverified'],metadata_match:['题录一致','Bibliography matches'],conflict:['发现冲突','Conflict detected'],insufficient_evidence:['证据不足','Insufficient metadata evidence']};
 const o:Record<OriginalState,readonly [string,string]>={not_established:['原件尚未核实','Original not established'],limited_html_integrity:['部分 HTML 原件校验通过','Limited HTML integrity match'],integrity_conflict:['原件校验冲突','Original integrity conflict']};
 return {bibliography:b[v.bibliography][i],original:o[v.original][i]};
}
