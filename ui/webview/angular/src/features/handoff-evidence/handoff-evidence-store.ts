import {DestroyRef,Injectable,InjectionToken,computed,inject,signal} from '@angular/core';
import {decodeHostMessage,type ResearchSnapshot} from '../../../../src/contracts.js';
import {decodeCoordinatorSnapshot,type CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import {decodeHandoffHistory,decodeHandoffDetail,decodeHandoffQuery,matchHandoffDetail,matchHandoffNavigation,counterpart,sameHandoffQuery,
 type HandoffHistory,type HandoffRow,type HandoffDetail,type HandoffQuery,type HandoffDetailQuery,type HandoffEndpoint,type HandoffNavigation} from '../../../../src/handoff-presentation.js';
import {decodeEvidencePage,decodeEvidenceQuery,verificationLabels,type EvidenceQuery,type EvidencePage,type ReferenceEvidence,type ClaimEvidence} from '../../../../src/research-evidence-presentation.js';
import type {HandoffNativeRequest} from '../../../../src/handoff-client.js';
import type {EvidenceRequest} from '../../../../src/evidence-client.js';

export type HandoffEvidenceIntent=HandoffNativeRequest|EvidenceRequest;
export interface HandoffEvidencePort{send(message:HandoffEvidenceIntent):void|boolean}
export const HANDOFF_EVIDENCE_PORT=new InjectionToken<HandoffEvidencePort>('Litshop research handoff/evidence owner');
type Locale='zh-CN'|'en-US';
interface Scope {readonly epoch:number;readonly projectId:string;readonly generation:string;readonly viewRevision:number;readonly participant?:HandoffQuery['participant'];readonly canReadEvidence:boolean;readonly locale:Locale}
interface CardState{expanded:boolean;detail?:HandoffDetail;failed?:boolean}
type Pending={kind:'detail';id:string;scope:Scope;query:HandoffDetailQuery;row:HandoffRow}|{kind:'evidence';id:string;scope:Scope;query:EvidenceQuery}|{kind:'navigate';id:string;scope:Scope;query:HandoffNavigation};
interface EvidenceState{open:boolean;selection:EvidenceQuery['selection'];offset:number;page?:EvidencePage;failed?:boolean}
const closedEvidence:EvidenceState={open:false,selection:'references',offset:0};
const rec=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const sameScope=(a:Scope,b:Scope)=>a.projectId===b.projectId&&a.generation===b.generation&&a.viewRevision===b.viewRevision&&a.participant?.kind===b.participant?.kind&&a.participant?.id===b.participant?.id&&a.canReadEvidence===b.canReadEvidence&&a.locale===b.locale;
const base=(s:Scope)=>({projectId:s.projectId,generation:s.generation,viewRevision:s.viewRevision});
const direction={incoming:['传入','Incoming'],outgoing:['传出','Outgoing']} as const;
const kind={evidence:['证据','Evidence'],experiment_plan:['实验方案','Experiment plan'],result:['结果','Result'],verification:['验证','Verification'],review_request:['审查请求','Review request'],review_feedback:['审查反馈','Review feedback'],phase_report:['阶段报告','Phase report']} as const;
const state={queued:['等待','Queued'],offered:['已提供','Offered'],retry_pending:['待重试','Retry pending'],exhausted:['重试耗尽','Exhausted'],host_acknowledged:['宿主确认','Host acknowledged'],uncertain:['结果未确认','Unconfirmed'],api_claimed:['待提交','API claimed'],api_admitted:['已受理','API admitted'],api_uncertain:['受理未确认','API uncertain']} as const;
const archive={completed:['已完成','Completed'],failed:['失败','Failed'],cancelled:['取消','Cancelled'],interrupted:['中断','Interrupted']} as const;
const referenceStatus={attached:['已关联','Attached'],missing:['文献失联','Missing'],detached:['已脱离','Detached']} as const;
const category={literature_authenticity:['文献真实性','Literature authenticity'],citation_support:['引用支撑','Citation support'],experiment_reproduction:['实验复现','Experiment reproduction'],code_reproduction:['代码复现','Code reproduction']} as const;
const outcome={supported:['支持','Supported'],not_supported:['不支持','Not supported'],inconclusive:['未确定','Inconclusive']} as const;
const association={attached_exact:['关联版本一致','Exact associated version'],missing:['关联文献缺失','Reference missing'],detached:['已解除关联','Detached'],exact_unavailable:['关联版本不可用','Exact associated version unavailable']} as const;
const availability={current_exact_manifest:['当前关联版本一致','Current exact version'],historical_locator_metadata_only:['仅历史定位信息','Historical locator only'],unresolved:['来源未解析','Unresolved source']} as const;
const grade={supported:['支持','Supported'],partial:['部分支持','Partially supported'],contradicted:['不支持','Contradicted'],insufficient:['证据不足','Insufficient'],unassessed:['未评估','Unassessed']} as const;
const unavailable={source_unavailable:['来源不可用','Source unavailable'],owner_cancelled:['已取消','Owner cancelled'],dispatch_uncertain:['派发结果未确认','Dispatch uncertain'],invalid_reply:['回复无效','Invalid reply']} as const;
const lang=(locale:Locale)=>locale==='en-US'?1:0;
const t=(locale:Locale,zh:string,en:string)=>locale==='en-US'?en:zh;
const join=(arr:(string|undefined)[])=>arr.filter(Boolean).join(' · ');
function endpointView(e:HandoffEndpoint,row:HandoffRow,locale:Locale,canNavigate:boolean){
 const other=counterpart(row),isOther=e.kind===other.kind&&e.id===other.id;
 return {name:e.title??(e.kind==='coordinator'?t(locale,'协调器','Coordinator'):t(locale,'未加载任务','Task unavailable')),icon:e.role?'icons/agent-'+e.role+'.svg':undefined,
  historical:isOther&&(e.location==='historical'||e.location==='unavailable')?t(locale,'原历史','Earlier record'):undefined,
  actionable:isOther&&!!e.title&&e.location==='exact',navigable:canNavigate&&isOther&&!!e.title&&e.location==='exact'};
}
function cardDetail(d:HandoffDetail,locale:Locale){
 const i=lang(locale);
 return {references:d.references.map(r=>({name:r.doi??t(locale,'关联文献','Linked literature'),meta:join([r.page!==undefined?t(locale,'第 '+r.page+' 页','Page '+r.page):r.section,referenceStatus[r.status][i]])})),
  artifacts:d.artifacts,todos:d.todoCount?t(locale,'剩余事项 ','Remaining items ')+d.todoCount:undefined,
  verification:d.verification?{title:category[d.verification.category][i]+' · '+outcome[d.verification.outcome][i],summary:d.verification.summary}:undefined};
}
function evidenceReference(r:ReferenceEvidence,locale:Locale){
 const v=r.verification?verificationLabels(r.verification,locale):undefined;
 return {key:r.referenceId,title:r.title||t(locale,'题名不可用','Title unavailable'),meta:join([association[r.association][lang(locale)],'v'+r.unitRevision,r.doi?'DOI '+r.doi:undefined]),
  source:undefined,check:v?.bibliography??t(locale,'无当前研究校验记录','No current research verification record'),
  reason:v?join([v.original,t(locale,'官方依据 ','Official receipts ')+r.verification!.officialReceipts]):undefined,
  count:r.claimCount?t(locale,'引文判断记录 ','Claim records ')+r.claimCount:undefined};
}
function evidenceClaim(r:ClaimEvidence,locale:Locale){
 const i=lang(locale);
 return {key:r.sequence,title:r.claimPreview??t(locale,'引文陈述未公开','Claim preview unavailable'),meta:join([r.sourceTitle??t(locale,'原关联题名不可用','Original reference title unavailable'),'v'+r.unitRevision,r.sourceDoi?'DOI '+r.sourceDoi:undefined]),
  source:join([r.locator.kind==='pdf'?t(locale,'PDF 页 ','PDF page ')+r.locator.page:t(locale,'原文片段','Source excerpt'),t(locale,'附件版本 ','Attachment v')+r.locator.attachmentVersion,availability[r.sourceAvailability][i]]),
  check:r.grade?join([grade[r.grade][i],r.observedTurn?t(locale,'实际判断轮次 ','Observed turn ')+r.observedTurn:undefined]):r.unavailable?unavailable[r.unavailable][i]:t(locale,'未确认评估','No verified assessment'),
  reason:r.reasonPreview,count:undefined};
}

/** Owner-scoped service: provide once for the actual WebView lifetime, not
 * once per rendered task. Separate exact wire sequences persist over scopes. */
@Injectable()
export class HandoffEvidenceStore{
 private readonly port=inject(HANDOFF_EVIDENCE_PORT,{optional:true});
 private readonly destroyRef=inject(DestroyRef);
 private readonly scope=signal<Scope|null>(null);
 private readonly history=signal<HandoffHistory|null>(null);
 private readonly cards=signal<ReadonlyMap<string,CardState>>(new Map());
 private readonly evidence=signal<EvidenceState>(closedEvidence);
 private readonly pending=signal<Pending|null>(null);
 private readonly navigationFeedback=signal(false);
 private timer?:ReturnType<typeof setTimeout>;
 private epoch=0;private handoffSequence=0;private evidenceSequence=0;private destroyed=false;
 readonly view=computed(()=>{
  const s=this.scope(),history=this.history(),cards=this.cards(),p=this.pending(),e=this.evidence(),locale=s?.locale??'zh-CN',i=lang(locale),connected=!!this.port,available=connected&&!p;
  const title=t(locale,'关联文献与引文判断','References and claim assessments');
  const rows=history?.rows.map(row=>{
   const c=cards.get(row.eventId),ref=row.referenceCount,artifact=row.artifactCount,todo=row.todoCount;
   return {key:row.eventId,direction:row.direction,wide:row.summary.length>72||((row.source.title?.length??0)+(row.target.title?.length??0))>32,
    label:direction[row.direction][i]+t(locale,'交接',' handoff'),source:endpointView(row.source,row,locale,available),target:endpointView(row.target,row,locale,available),
    state:state[row.state][i],stateKind:row.state,kind:direction[row.direction][i]+' · '+(row.ownerReplacement?t(locale,'用户审核的历史交接','Owner-reviewed archived handoff'):kind[row.kind][i]),
    archived:row.ownerReplacement?t(locale,'旧任务归档前：','Before archive: ')+archive[row.ownerReplacement.archivedSourceStatus][i]:undefined,
    route:row.route?{label:row.route.outputPort+' → '+row.route.inputSlot,turn:t(locale,'轮次 ','Turn ')+row.route.sourceTurn,title:t(locale,'已记录的冻结图版本 ','Recorded frozen graph revision ')+row.route.graphRevision+' · '+row.route.protocol.toUpperCase()}:undefined,
    summary:row.summary,expanded:!!c?.expanded,expandable:connected&&(available||!!c?.expanded||!!c?.detail),loading:p?.kind==='detail'&&p.query.eventId===row.eventId,failed:!!c?.failed,
    detail:c?.detail?cardDetail(c.detail,locale):undefined,
    created:new Intl.DateTimeFormat(locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hourCycle:'h23'}).format(row.createdMs),
    updated:t(locale,'更新：','Updated: ')+new Date(row.updatedMs).toLocaleString(locale)+t(locale,' · 尝试 ',' · Attempts ')+row.attempts,
    counts:[ref?t(locale,'文献 ','Refs ')+ref:undefined,artifact?t(locale,'成果 ','Files ')+artifact:undefined,todo?t(locale,'事项 ','Items ')+todo:undefined].filter((v):v is string=>!!v)};
  })??[];
  const page=e.page,records=page?.selection==='references'?page.rows.map(r=>evidenceReference(r,locale)):page?.selection==='claims'?page.rows.map(r=>evidenceClaim(r,locale)):[];
  return {scope:s,rows,hasMore:!!history?.hasMore,more:t(locale,'仅显示已完整读取的交接记录','Only fully loaded handoff records shown'),
   loading:t(locale,'读取中','Loading'),failed:t(locale,'交接详情不可用','Handoff details unavailable'),
   navigationFailure:this.navigationFeedback()?t(locale,'未确认跳转结果，请重新选择任务','Navigation unconfirmed; select the task again'):'',
   evidence:{visible:s?.canReadEvidence===true&&connected,canOpen:s?.canReadEvidence===true&&available,open:e.open,title,selection:e.selection,offset:e.offset,
    close:t(locale,'关闭','Close'),references:t(locale,'关联文献','References'),claims:t(locale,'引文判断','Claims'),previous:t(locale,'上一页','Previous'),next:t(locale,'下一页','Next'),
    canSelect:!!s?.canReadEvidence&&available,canPrevious:!!page&&e.offset>0&&available,canNext:page?.nextOffset!==undefined&&available,
    pageLabel:page&&page.total>0?(e.offset+1)+'–'+(e.offset+page.rows.length)+' / '+page.total:'',
    busy:p?.kind==='evidence',records,empty:!!page&&records.length===0,emptyLabel:t(locale,'尚无记录','No records'),
    error:e.failed?t(locale,'证据暂不可用，请重新打开查看。','Evidence unavailable; reopen to inspect again.'):'',
    loading:t(locale,'读取记录…','Reading records…')}};
 });
 constructor(){this.destroyRef.onDestroy(()=>{this.destroyed=true;this.clear();});}
 /** Called only *after* the parent ResearchPanelOwner accepts its typed
  * projection. Never interpret a coordinator offer as a selected actor. */
 bindSnapshot(raw:ResearchSnapshot):boolean{
  const decoded=decodeHostMessage({version:1,type:'research.snapshot',snapshot:raw});
  if(!decoded||decoded.type!=='research.snapshot'||this.destroyed)return false;
  const s=decoded.snapshot,p=s.progress;
  if(!p?.projectGeneration){this.clear();return true;}
  if(p.selection==='task'){
   const q=decodeHandoffQuery({projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision,participant:{kind:'task',id:s.taskId}});
   if(!q){this.clear();return false;}
   return this.bind({...q,epoch:0,canReadEvidence:false,locale:s.locale??'zh-CN'});
  }
  const q=decodeEvidenceQuery({projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision,selection:'references',offset:0});
  if(!q||s.taskId!==s.projectId){this.clear();return false;}
  return this.bind({projectId:q.projectId,generation:q.generation,viewRevision:q.viewRevision,epoch:0,canReadEvidence:p.canReadEvidence===true,locale:s.locale??'zh-CN'});
 }
 bindCoordinator(raw:CoordinatorSnapshot,locale:Locale='zh-CN'):boolean{
  const c=decodeCoordinatorSnapshot(raw);if(!c?.main||this.destroyed)return false;
  const q=decodeHandoffQuery({projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,participant:{kind:'coordinator',id:c.main.conversationId}});
  if(!q)return false;
  return this.bind({...q,epoch:0,canReadEvidence:false,locale});
 }
 private bind(next:Scope):boolean{
  const old=this.scope();if(old&&sameScope(old,next))return true;
  if(old?.projectId===next.projectId&&(BigInt(next.generation)<BigInt(old.generation)||next.generation===old.generation&&next.viewRevision<old.viewRevision))return false;
  this.clear();this.scope.set({...next,epoch:this.epoch});return true;
 }
 clear():void{this.epoch++;this.scope.set(null);this.history.set(null);this.cards.set(new Map());this.evidence.set(closedEvidence);this.finish();this.navigationFeedback.set(false);}
 private finish(){if(this.timer!==undefined)clearTimeout(this.timer);this.timer=undefined;this.pending.set(null);}
 private exact(expected:Scope|null):Scope|null{const s=this.scope();return !this.destroyed&&s&&expected&&expected.epoch===s.epoch&&sameScope(expected,s)?s:null;}
 private updateCard(key:string,change:Partial<CardState>){this.cards.update(old=>{const c=new Map(old);c.set(key,{expanded:false,...old.get(key),...change});return c;});}
 private start(p:Pending,intent:HandoffEvidenceIntent):boolean{
  if(!this.port||this.pending()||!this.exact(p.scope))return false;
  this.pending.set(p);this.timer=setTimeout(()=>{if(this.pending()===p)this.fail(p);},15_000);
  try{if(this.port.send(intent)===false){if(this.pending()===p)this.fail(p);return false;}return true;}catch{if(this.pending()===p)this.fail(p);return false;}
 }
 private fail(p:Pending){if(this.pending()!==p)return;this.finish();if(!this.exact(p.scope))return;
  if(p.kind==='detail')this.updateCard(p.query.eventId,{failed:true});
  else if(p.kind==='evidence'&&this.evidence().open)this.evidence.update(e=>({...e,failed:true}));
  else if(p.kind==='navigate')this.navigationFeedback.set(true);
 }
 private handoffId():string|undefined{return this.handoffSequence<Number.MAX_SAFE_INTEGER?'handoff-'+(++this.handoffSequence):undefined;}
 private evidenceId():string|undefined{return this.evidenceSequence<Number.MAX_SAFE_INTEGER?'evidence-'+(++this.evidenceSequence):undefined;}
 receive(raw:unknown):boolean{
  if(this.destroyed)return false;
  let v:unknown;try{v=structuredClone(raw);}catch{return false;}
  if(!rec(v)||v.version!==1)return false;
  if(v.type==='research.handoff-history.snapshot'){
    if(Object.keys(v).length!==3)return false;
    const h=decodeHandoffHistory(v.history),s=this.scope();
    if(!h||!s?.participant||!sameHandoffQuery(h,{...base(s),participant:s.participant}))return false;
    const old=this.history();if(old&&JSON.stringify(old)===JSON.stringify(h))return true;
    // Replacing a journal projection invalidates old exact detail receipts.
    if(this.pending()?.kind==='detail'||this.pending()?.kind==='navigate')this.finish();
    this.history.set(h);this.cards.set(new Map());this.navigationFeedback.set(false);return true;
  }
  if(v.type==='research.handoff-detail.response'){
    if(typeof v.requestId!=='string'||Object.keys(v).some(k=>!['version','type','requestId','detail'].includes(k)))return false;
    const p=this.pending();if(p?.kind!=='detail'||p.id!==v.requestId)return true;
    const h=this.history(),row=h?.rows.find(r=>r.eventId===p.query.eventId);
    if(!this.exact(p.scope)||!row||row!==p.row){this.finish();return true;}
    const detail=decodeHandoffDetail(v.detail,p.query,row);this.finish();
    this.updateCard(p.query.eventId,detail?{detail,failed:false}:{failed:true});return true;
  }
  if(v.type==='research.evidence.response'){
    if(typeof v.requestId!=='string'||Object.keys(v).some(k=>!['version','type','requestId','page'].includes(k)))return false;
    const p=this.pending();if(p?.kind!=='evidence'||p.id!==v.requestId)return true;
    const e=this.evidence(),page=decodeEvidencePage(v.page,p.query);this.finish();
    if(this.exact(p.scope)&&e.open&&e.selection===p.query.selection&&e.offset===p.query.offset)this.evidence.set({...e,page,failed:!page});return true;
  }
  return false;
 }
 toggleHandoff(expected:Scope|null,key:string):boolean{
  const s=this.exact(expected),h=this.history(),row=h?.rows.find(r=>r.eventId===key),c=this.cards().get(key);if(!s?.participant||!h||!row||!this.port)return false;
  if(c?.expanded){this.updateCard(key,{expanded:false});return true;}
  if(c?.detail){this.updateCard(key,{expanded:true,failed:false});return true;}
  if(this.pending())return false;
  const q=matchHandoffDetail(h,{...base(s),participant:s.participant,eventId:key});if(!q)return false;const id=this.handoffId();if(!id)return false;
  this.updateCard(key,{expanded:true,failed:false});return this.start({kind:'detail',id,scope:s,query:q,row},{version:1,type:'research.handoff-detail.request',requestId:id,query:q});
 }
 navigate(expected:Scope|null,key:string):boolean{
  const s=this.exact(expected),h=this.history(),row=h?.rows.find(r=>r.eventId===key);
  if(!s?.participant||!h||!row||!this.port||this.pending())return false;
  const target=counterpart(row),q=matchHandoffNavigation(h,{...base(s),participant:s.participant,eventId:key,target:{kind:target.kind,id:target.id}});if(!q)return false;const id=this.handoffId();if(!id)return false;
  this.navigationFeedback.set(false);return this.start({kind:'navigate',scope:s,id,query:q},{version:1,type:'research.handoff.navigate',requestId:id,query:q});
 }
 /** SharedResearchBridge publishes a selected coordinator after an exact
  * handoff navigation without a coordinator offer. Consume only the issued
  * target, current origin epoch and still-matching journal witness. The
  * host contract requires the same graph/viewRevision, never rebases it. */
 admitCoordinatorNavigation(raw:CoordinatorSnapshot):boolean{
  const c=decodeCoordinatorSnapshot(raw);
  return !!c?.main&&this.admitNavigation(c.projectId,c.generation,c.viewRevision,{kind:'coordinator',id:c.main.conversationId});
 }
 /** If a host returns a task projection directly, the same fence is
  * available. A host which explicitly clears/replaces the view has retired
  * the old proof; never transfer it across a clear. */
 admitTaskNavigation(raw:ResearchSnapshot):boolean{
  const d=decodeHostMessage({version:1,type:'research.snapshot',snapshot:raw});
  if(!d||d.type!=='research.snapshot'||d.snapshot.progress?.selection!=='task'||!d.snapshot.progress.projectGeneration)return false;
  const s=d.snapshot;
  return this.admitNavigation(s.projectId,s.progress!.projectGeneration!,s.revision,{kind:'task',id:s.taskId});
 }
 private admitNavigation(projectId:string,generation:string,revision:number,target:HandoffNavigation['target']):boolean{
  const p=this.pending(),h=this.history();
  if(p?.kind!=='navigate'||!h||!this.exact(p.scope)||!matchHandoffNavigation(h,p.query))return false;
  const q=p.query;
  if(q.projectId!==projectId||q.generation!==generation||q.viewRevision!==revision||q.target.kind!==target.kind||q.target.id!==target.id)return false;
  this.finish();return true;
 }
 openEvidence(expected:Scope|null):boolean{const s=this.exact(expected);if(!s?.canReadEvidence||!this.port||this.pending())return false;return this.loadEvidence(s,'references',0);}
 closeEvidence():void{this.evidence.set(closedEvidence);}
 selectEvidence(expected:Scope|null,selection:EvidenceQuery['selection']):boolean{const s=this.exact(expected),e=this.evidence();return !!s?.canReadEvidence&&e.open&&selection!==e.selection&&this.loadEvidence(s,selection,0);}
 pageEvidence(expected:Scope|null,direction:'previous'|'next'):boolean{
  const s=this.exact(expected),e=this.evidence(),page=e.page;if(!s?.canReadEvidence||!e.open||!page)return false;
  const offset=direction==='previous'?(e.offset>0?Math.max(0,e.offset-16):undefined):page.nextOffset;
  return offset!==undefined&&this.loadEvidence(s,e.selection,offset);
 }
 private loadEvidence(s:Scope,selection:EvidenceQuery['selection'],offset:number):boolean{
  if(!s.canReadEvidence||!this.port||this.pending())return false;
  const q=decodeEvidenceQuery({...base(s),selection,offset});if(!q)return false;const id=this.evidenceId();if(!id)return false;
  this.evidence.set({open:true,selection,offset});return this.start({kind:'evidence',id,scope:s,query:q},{version:1,type:'research.evidence.request',requestId:id,query:q});
 }
}
