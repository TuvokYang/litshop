import {DOCUMENT} from '@angular/common';
import {computed,DestroyRef,inject,Injectable,InjectionToken,signal} from '@angular/core';
import {decodeQuickHistoryIntent,decodeQuickHistoryState,type QuickHistoryIntent,type QuickHistoryOutcome,type QuickHistoryState} from '../../../../src/quick-assistant-history-contract.js';
import type {OwnerMessagePort} from '../../shared/owner-mount/vscode-owner-port';

export type QuickHistoryMessage=QuickHistoryIntent|{version:1;type:'quickAssistant.archiveReady'};
export const QUICK_HISTORY_OWNER=new InjectionToken<OwnerMessagePort<QuickHistoryMessage>>('Existing archived assistant owner');
const labels={
 'zh-CN':{title:'助手历史',unavailable:'历史暂不可用。',empty:'暂无已归档对话。',untitled:'未命名对话',back:'返回',messages:'条消息',user:'你',assistant:'助手',continues:'未完',artifacts:'已归档成果',emptyMessages:'没有保存的消息。',emptyArtifacts:'暂无已归档文件。',more:'下一页',loading:'加载中'},
 'en-US':{title:'Assistant history',unavailable:'History unavailable.',empty:'No archived conversations.',untitled:'Untitled conversation',back:'Back',messages:'messages',user:'You',assistant:'Assistant',continues:'Continued',artifacts:'Archived artifacts',emptyMessages:'No saved messages.',emptyArtifacts:'No archived files.',more:'Next page',loading:'Loading'},
} as const;
const outcomes:Record<QuickHistoryOutcome,readonly[string,string]>={completed:['完成','Completed'],cancelled:['已取消','Cancelled'],interrupted:['已中断','Interrupted'],failed:['失败','Failed'],closed:['已关闭','Closed']};
@Injectable()
export class QuickHistoryStore{
 private readonly port=inject(QUICK_HISTORY_OWNER);
 private readonly destroy=inject(DestroyRef);
 private readonly locale=inject(DOCUMENT).documentElement.lang==='en-US'?'en-US':'zh-CN';
 private readonly state=signal<QuickHistoryState|null>(null);
 private readonly pending=signal(false);
 private started=false;
 private retired=false;
 private readonly format=new Intl.NumberFormat(this.locale,{style:'unit',unit:'byte',notation:'compact'});
 readonly view=computed(()=>{
  const s=this.state(),l=labels[this.locale],status=(o:QuickHistoryOutcome)=>outcomes[o][this.locale==='en-US'?1:0];
  return {labels:l,revision:s?.revision??0,phase:s?.phase??'loading',pending:this.pending(),title:s?.title||l.untitled,outcome:s?.outcome?status(s.outcome):'',more:s?.more??false,
   rows:(s?.rows??[]).map(r=>({key:r.key,title:r.title||l.untitled,status:status(r.outcome)+' · '+r.messageCount+' '+l.messages})),
   messages:(s?.messages??[]).map(m=>({...m,by:m.role==='user'?l.user:l.assistant})),
   artifacts:(s?.artifacts??[]).map(a=>({name:a.name,size:this.format.format(a.bytes)}))};
 });
 constructor(){this.destroy.onDestroy(()=>{this.retired=true;this.state.set(null);this.pending.set(false);});}
 start(){
  if(this.started||this.retired)return;this.started=true;
  this.destroy.onDestroy(this.port.subscribe(raw=>this.receive(raw)));
  this.port.send({version:1,type:'quickAssistant.archiveReady'});
 }
 receive(raw:unknown):boolean{
  const next=decodeQuickHistoryState(raw),old=this.state();
  if(this.retired||!next||old&&next.revision<=old.revision)return false;
  this.state.set(next);this.pending.set(false);return true;
 }
 dispatch(revision:number,operation:QuickHistoryIntent['operation'],key?:string):boolean{
  const s=this.state();if(this.retired||!s||this.pending()||s.revision!==revision||s.phase==='unavailable')return false;
  if(operation==='open'&&(s.phase!=='list'||!s.rows.some(r=>r.key===key))||operation==='back'&&s.phase!=='detail'||operation==='more'&&!s.more)return false;
  const intent=decodeQuickHistoryIntent({version:1,type:'quickAssistant.archiveIntent',revision,operation,...(key!==undefined?{key}:{})});
  if(!intent)return false;this.pending.set(true);
  try{this.port.send(intent);return true;}catch{return false;} // ambiguous post: wait for newer owner state, never resend.
 }
}
