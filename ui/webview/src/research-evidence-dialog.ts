import {decodeEvidencePage,verificationLabels,type EvidencePage,type EvidenceQuery,type ReferenceEvidence,type ClaimEvidence} from './research-evidence-presentation.js';
export type EvidenceLoader=(query:EvidenceQuery,signal:AbortSignal)=>Promise<EvidencePage|undefined>;
/** Dialog is bound to the exact board generation/head captured on open.
 * A stale response is never rebound to the new project, and no owner action
 * can be sent from these controls. */
export function createEvidenceDialog(doc:Document,scope:Pick<EvidenceQuery,'projectId'|'generation'|'viewRevision'>,load:EvidenceLoader,locale:'zh-CN'|'en-US'){
 const en=locale==='en-US',t=(a:string,b:string)=>en?b:a;
 const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text='')=>{const n=doc.createElement(tag);n.className=cls;n.textContent=text;return n};
 const dialog=el('dialog','graph-records-dialog research-evidence-dialog'),head=el('header','graph-records-header'),close=el('button','graph-records-close','×');close.type='button';close.setAttribute('aria-label',t('关闭','Close'));head.append(el('span','',t('关联文献与引文判断','References and claim assessments')),close);dialog.append(head);
 const tabs=el('div','graph-records-tabs'),body=el('div','graph-records-content evidence-records'),foot=el('div','evidence-pager');dialog.append(tabs,body,foot);
 let selection:EvidenceQuery['selection']='references',offset=0,controller:AbortController|undefined,closed=false,stale=false;
 const reference=(r:ReferenceEvidence)=>{
   const row=el('article','evidence-record');row.append(el('div','evidence-title',r.title||t('题名不可用','Title unavailable')));
   const assoc={attached_exact:t('关联版本一致','Exact associated version'),missing:t('关联文献缺失','Reference missing'),detached:t('已解除关联','Detached'),exact_unavailable:t('关联版本不可用','Exact associated version unavailable')}[r.association];
   const meta=el('div','evidence-meta',assoc+' · v'+r.unitRevision+(r.doi?' · DOI '+r.doi:''));row.append(meta);
   if(r.verification){const v=verificationLabels(r.verification,locale);row.append(el('div','evidence-check',v.bibliography),el('div','evidence-meta',v.original+' · '+t('官方依据 ','Official receipts ')+r.verification.officialReceipts));}else row.append(el('div','evidence-meta',t('无当前研究校验记录','No current research verification record')));
   if(r.claimCount)row.append(el('div','evidence-meta',t('引文判断记录 ','Claim records ')+r.claimCount));return row;
 };
 const claim=(r:ClaimEvidence)=>{
   const row=el('article','evidence-record');row.append(el('div','evidence-title',r.claimPreview??t('引文陈述未公开','Claim preview unavailable')));
   row.append(el('div','evidence-meta',(r.sourceTitle??t('原关联题名不可用','Original reference title unavailable'))+' · v'+r.unitRevision+(r.sourceDoi?' · DOI '+r.sourceDoi:'')));
   const source=r.locator.kind==='pdf'?t('PDF 页 ','PDF page ')+r.locator.page:t('原文 UTF-8 字节 ','Original UTF-8 bytes ')+r.locator.offset+' + '+r.locator.length;
   const availability={current_exact_manifest:t('当前清单精确匹配','Current exact manifest'),historical_locator_metadata_only:t('仅历史定位元数据','Historical locator metadata only'),unresolved:t('来源未解析','Unresolved source')}[r.sourceAvailability];
   row.append(el('div','evidence-meta',source+' · '+t('附件版本 ','Attachment v')+r.locator.attachmentVersion+' · '+availability));
   if(r.state==='assessed'&&r.grade){const grade={supported:t('支持','Supported'),partial:t('部分支持','Partially supported'),contradicted:t('不支持','Contradicted'),insufficient:t('证据不足','Insufficient'),unassessed:t('未评估','Unassessed')}[r.grade];row.append(el('div','evidence-check',grade+' · '+t('实际判断轮次 ','Observed turn ')+r.observedTurn));if(r.reasonPreview)row.append(el('div','evidence-reason',r.reasonPreview));}
   else{const info=r.unavailable?{source_unavailable:t('来源不可用','Source unavailable'),owner_cancelled:t('已取消','Owner cancelled'),dispatch_uncertain:t('派发结果未确认','Dispatch uncertain'),invalid_reply:t('回复无效','Invalid reply')}[r.unavailable]:t('未确认评估','No verified assessment');row.append(el('div','evidence-check',info));}
   return row;
 };
 const tabsRender=()=>{tabs.replaceChildren();for(const [key,label]of [['references',t('关联文献','References')],['claims',t('引文判断','Claims')]] as const){const b=el('button','graph-records-tab',label);b.type='button';b.classList.toggle('selected',key===selection);b.setAttribute('aria-pressed',String(key===selection));b.onclick=()=>{if(key===selection)return;selection=key;offset=0;void update()};tabs.append(b)}};
 const update=async()=>{
   if(closed||stale)return;controller?.abort();const abort=new AbortController();controller=abort;const q:EvidenceQuery={...scope,selection,offset};tabsRender();body.replaceChildren(el('div','muted',t('读取记录…','Reading records…')));foot.replaceChildren();
   try{const page=decodeEvidencePage(await load(q,abort.signal),q);if(closed||abort.signal.aborted)return;if(!page)throw Error('Evidence unavailable');body.replaceChildren();
     if(page.selection==='references')page.rows.forEach(r=>body.append(reference(r)));else page.rows.forEach(r=>body.append(claim(r)));
     if(!page.rows.length)body.append(el('div','muted',t('尚无记录','No records')));
     const prev=el('button','graph-records-tab',t('上一页','Previous'));prev.type='button';prev.disabled=offset===0;prev.onclick=()=>{offset=Math.max(0,offset-16);void update()};
     const next=el('button','graph-records-tab',t('下一页','Next'));next.type='button';next.disabled=page.nextOffset===undefined;next.onclick=()=>{if(page.nextOffset!==undefined){offset=page.nextOffset;void update()}};
     if(offset>0||page.nextOffset!==undefined)foot.append(prev,el('span','evidence-meta',page.total?String(offset+1)+'–'+String(offset+page.rows.length)+' / '+page.total:'0'),next);
   }catch{if(!closed&&!abort.signal.aborted)body.replaceChildren(el('div','muted',t('证据暂不可用，请重新打开查看。','Evidence unavailable; reopen to inspect again.')));}
 };
 const dispose=()=>{if(closed)return;closed=true;controller?.abort();if(dialog.open)dialog.close();dialog.remove();};
 close.addEventListener('click',dispose);dialog.addEventListener('close',dispose,{once:true});
 const invalidate=()=>{if(closed||stale)return;stale=true;controller?.abort();for(const button of [...tabs.querySelectorAll('button'),...foot.querySelectorAll('button')])button.disabled=true;foot.replaceChildren(el('span','evidence-meta',t('研究状态已变化。关闭后重新查看。','Research state changed. Reopen to refresh.')));};
 return {dialog,start:()=>void update(),dispose,invalidate};
}
