import {counterpart,type HandoffRow,type HandoffEndpoint,type HandoffDetail} from './handoff-presentation.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const kind={evidence:['证据','Evidence'],experiment_plan:['实验方案','Experiment plan'],result:['结果','Result'],verification:['验证','Verification'],review_request:['审查请求','Review request'],review_feedback:['审查反馈','Review feedback'],phase_report:['阶段报告','Phase report']} as const;
// Distinguish scheduler state, host receipt and real API admission. Admission
// is not a provider result or fabricated delivery/completion.
const state={queued:['等待','Queued'],offered:['已提供','Offered'],retry_pending:['待重试','Retry pending'],exhausted:['重试耗尽','Exhausted'],host_acknowledged:['宿主确认','Host acknowledged'],uncertain:['结果未确认','Unconfirmed'],api_claimed:['待提交','API claimed'],api_admitted:['已受理','API admitted'],api_uncertain:['受理未确认','API uncertain']} as const;
const archivedStatus={completed:['已完成','Completed'],failed:['失败','Failed'],cancelled:['取消','Cancelled'],interrupted:['中断','Interrupted']} as const;
const referenceStatus={attached:['已关联','Attached'],missing:['文献失联','Missing'],detached:['已脱离','Detached']} as const;
const category={literature_authenticity:['文献真实性','Literature authenticity'],citation_support:['引用支撑','Citation support'],experiment_reproduction:['实验复现','Experiment reproduction'],code_reproduction:['代码复现','Code reproduction']} as const;
const outcome={supported:['支持','Supported'],not_supported:['不支持','Not supported'],inconclusive:['未确定','Inconclusive']} as const;
export function renderHandoffCard(row:HandoffRow,locale:'zh-CN'|'en-US',icons:URL,options:{navigate?:(endpoint:HandoffEndpoint)=>void;toggle?:()=>void;expanded:boolean;detail?:HandoffDetail;loading?:boolean;failed?:boolean}){
 const en=locale==='en-US'?1:0,t=(zh:string,english:string)=>en?english:zh;
 const card=el('article','message handoff-card '+row.direction+(row.summary.length>72||((row.source.title?.length??0)+(row.target.title?.length??0))>32?' handoff-wide':''));card.setAttribute('aria-label',row.direction==='incoming'?t('传入交接','Incoming handoff'):t('传出交接','Outgoing handoff'));
 const head=el('div','handoff-heading');const other=counterpart(row);
 const endpoint=(e:HandoffEndpoint)=>{
  const click=!!options.navigate&&!!e.title&&e.id===other.id&&e.location==='exact';
  const n=el(click?'button':'span','handoff-endpoint');if(n instanceof HTMLButtonElement){n.type='button';n.onclick=()=>options.navigate!(e);}
  if(e.role){const glyph=el('img','glyph');glyph.src=new URL('agent-'+e.role+'.svg',icons).href;glyph.alt='';glyph.setAttribute('aria-hidden','true');n.append(glyph)}
  n.append(el('span','handoff-name',e.title??(e.kind==='coordinator'?t('协调器','Coordinator'):t('未加载任务','Task unavailable'))));if(e.id===other.id&&!click&&(e.location==='historical'||e.location==='unavailable')){n.append(el('small','handoff-historical',t('原历史','Earlier record')));n.title=t('交接来自原历史会话；当前会话不是同一次执行。','This belongs to the original history, not the current execution.')}return n;
 };
 head.append(endpoint(row.source));const arrow=el('img','glyph handoff-arrow');arrow.src=new URL('chevron-right.svg',icons).href;arrow.alt=t('发往','to');head.append(arrow,endpoint(row.target),el('span','spacer'));
 const badge=el('span','handoff-state '+row.state,state[row.state][en]);head.append(badge);card.append(head);
 const body=el(options.toggle?'button':'div','handoff-summary');if(body instanceof HTMLButtonElement){body.type='button';body.setAttribute('aria-expanded',String(options.expanded));body.onclick=options.toggle!;}
 const label=el('div','handoff-kind',(row.direction==='incoming'?t('传入','Incoming'):t('传出','Outgoing'))+' · '+(row.ownerReplacement?t('用户审核的历史交接','Owner-reviewed archived handoff'):kind[row.kind][en]));if(options.toggle){const chevron=el('img','glyph handoff-chevron');chevron.src=new URL('chevron-down.svg',icons).href;chevron.alt='';label.append(chevron)}
 body.append(label);if(row.ownerReplacement){const origin=el('small','muted',t('旧任务归档前：','Before archive: ')+archivedStatus[row.ownerReplacement.archivedSourceStatus][en]);origin.title=t('用户审核的历史上下文，不是旧 Agent 新发出的消息。','Owner-reviewed archived context, not a new message from the old Agent.');body.append(origin)}if(row.route){const route=el('div','handoff-route'),ports=el('span','handoff-route-ports',row.route.outputPort+' → '+row.route.inputSlot);route.append(ports,el('small','muted',t('轮次 ','Turn ')+row.route.sourceTurn));route.title=t('已记录的冻结图版本 ','Recorded frozen graph revision ')+row.route.graphRevision+' · '+row.route.protocol.toUpperCase();body.append(route)}body.append(el('div','handoff-text',row.summary));card.append(body);
 if(options.expanded){const content=el('div','handoff-detail');
  if(options.loading)content.append(el('small','muted',t('读取中','Loading')));else if(options.failed)content.append(el('small','muted',t('交接详情不可用','Handoff details unavailable')));
  const d=options.detail;if(d){
   for(const r of d.references){const v=el('div','handoff-detail-row');const name=r.doi??t('关联文献','Linked literature');v.append(el('span','',name),el('small','muted',[r.page!==undefined?(en?'Page '+r.page:'第 '+r.page+' 页'):r.section,referenceStatus[r.status][en]].filter(Boolean).join(' · ')));content.append(v)}
   for(const p of d.artifacts){const v=el('div','handoff-detail-row');v.append(el('span','handoff-file',p));content.append(v)}
   if(d.todoCount)content.append(el('small','muted',t('剩余事项 ','Remaining items ')+d.todoCount));
   if(d.verification){const v=el('div','handoff-verification');v.append(el('div','',category[d.verification.category][en]+' · '+outcome[d.verification.outcome][en]),el('div','handoff-text',d.verification.summary));content.append(v)}
  }
  card.append(content);
 }
 const foot=el('div','handoff-meta');foot.title=t('更新：','Updated: ')+new Date(row.updatedMs).toLocaleString(locale)+t(' · 尝试 ',' · Attempts ')+row.attempts;foot.append(el('span','',new Intl.DateTimeFormat(locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hourCycle:'h23'}).format(row.createdMs)),el('span','spacer'));
 if(row.referenceCount)foot.append(el('span','',t('文献 ','Refs ')+row.referenceCount));if(row.artifactCount)foot.append(el('span','',t('成果 ','Files ')+row.artifactCount));if(row.todoCount)foot.append(el('span','',t('事项 ','Items ')+row.todoCount));card.append(foot);
 return card;
}
