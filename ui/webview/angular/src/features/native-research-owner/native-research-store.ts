import {DestroyRef, Injectable, computed, inject, signal} from '@angular/core';
import {decodeNativeResearchView,decodeNativeResearchIntent,nativeComposerOperation,nativeResearchFailureLabel,isNewTaskCommand,isReservedNewTaskCommand,
  type NativeResearchView,type NativeResearchIntent,type NativeResearchOperation,type NativeResearchState} from '../../../../src/native-research-contract.js';
import {projectMessageBlocks} from '../../shared/message-content/message-blocks';
import {NATIVE_RESEARCH_GLYPH,NATIVE_RESEARCH_OWNER} from './native-research-owner';

export interface NativeResearchScope {readonly revision:number}
interface Pending {readonly revision:number;readonly operation:NativeResearchOperation;readonly text:string;readonly edit:number;readonly acknowledged:boolean;readonly uncertain:boolean}
const labels=(en:boolean)=>en?{
  loading:'Waiting for the task',noOwner:'Open the task in the desktop app',summary:'Toggle summary',progress:'Research progress',
  refresh:'Refresh',graph:'Research graph',resident:'Resident verifier',reclaim:'Request task reclaim',connect:'Connect Agent',close:'Close session',
  send:'Send',stop:'Pause',newtask:'New task',input:'Enter message',replacementInput:'Enter /newtask to create a successor',hint:'Ctrl+Enter Send',replacementHint:'/newtask · Ctrl+Enter',
  invalid:'/newtask takes no arguments',denied:'This task cannot be replaced',manual:'Follow-up to a historical task (original record unchanged)',
  missing:'History missing',unavailable:'History unavailable',limited:'Only fully loaded records shown',partial:'Message continues in next page',
  live:'Live response, partial preview',preview:'Live preview incomplete',more:'Load more history',empty:'No recorded conversation yet',connectFirst:'Connect an Agent to start',
  archive:'History write failed; do not resend',applied:'Old task archived; successor pending (not launched)',uncertainReplacement:'Replacement outcome unconfirmed; inspect records, do not replay',
  requested:'Awaiting Coordinator',approved:'Approved; awaiting reassignment',rejected:'Rejected',consumed:'Returned to pending',
  pending:'Awaiting owner result',uncertain:'Delivery uncertain; do not resend automatically',notSent:'Operation not admitted',
  done:'Done',running:'Running',waiting:'Pending',invalidated:'Invalidated',all:'All progress complete',start:'Start',end:'End',invalidatedTime:'Invalidated',
}:{
  loading:'正在等待任务',noOwner:'请在桌面端打开任务',summary:'折叠摘要',progress:'研究进度',
  refresh:'刷新',graph:'研究图',resident:'常驻验证器',reclaim:'请求收回任务',connect:'连接 Agent',close:'关闭会话',
  send:'发送',stop:'暂停',newtask:'新任务',input:'输入消息',replacementInput:'输入 /newtask 创建后继任务',hint:'Ctrl+Enter 发送',replacementHint:'/newtask · Ctrl+Enter',
  invalid:'/newtask 不接受参数',denied:'当前任务不能创建后继任务',manual:'历史任务后续对话（不修改原任务记录）',
  missing:'记录缺失',unavailable:'历史记录暂不可用',limited:'仅显示已完整读取的记录',partial:'此消息尚未加载完整',
  live:'正在回复，预览部分内容',preview:'回复预览不完整',more:'加载后续记录',empty:'还没有对话记录',connectFirst:'连接 Agent 后开始对话',
  archive:'记录失败，请勿重发',applied:'旧任务已归档；后继任务待执行（未启动）',uncertainReplacement:'续接结果未确认，请检查记录，勿重复操作',
  requested:'待协调器决定',approved:'已批准，待重新分派',rejected:'已拒绝',consumed:'已恢复待分派',
  pending:'等待操作结果',uncertain:'操作结果未确认，请勿自动重发',notSent:'操作未受理',
  done:'完成',running:'进行中',waiting:'待处理',invalidated:'失效',all:'进度全部完成',start:'开始',end:'结束',invalidatedTime:'失效',
};
const phases = {disconnected:['未连接','Disconnected'],opening:['连接中','Connecting'],ready:['就绪','Ready'],running:['运行中','Running'],closing:['关闭中','Closing'],closed:['已关闭','Closed'],failed:['失败','Failed']} as const;
const phaseLabel=(s:NativeResearchState,locale:NativeResearchView['locale'],l:ReturnType<typeof labels>)=>s.connectionFailure?nativeResearchFailureLabel(s.connectionFailure,locale):s.archiveFailed?l.archive:phases[s.phase][locale==='en-US'?1:0];
const date=(ms:number|undefined,locale:string)=>ms===undefined||ms>8640000000000000?undefined:new Intl.DateTimeFormat(locale,{dateStyle:'short',timeStyle:'medium'}).format(ms);
function contentKey(s:NativeResearchView):string{
  const v=s.state;
  // Native bridge deliberately publishes busy true/false at the *same*
  // revision. No authority/history/content field may otherwise change.
  return JSON.stringify([s.kind,s.role,s.locale,s.title,s.summary,s.todos,s.canControlGraph,s.canControlResident,s.canReplaceTask,s.replacementOutcome,s.messages,s.hasMore,s.historyIssue,
    v.phase,v.canStart,v.canSend,v.canStop,v.canClose,v.canReclaim,v.workerReaped,v.archiveFailed,v.activeText,v.previewTruncated,v.reclaim,v.connectionFailure]);
}
function allowed(s:NativeResearchView,op:NativeResearchOperation,text:string):boolean{
  if(s.busy||s.replacementOutcome)return false;
  switch(op){
    case 'send':case 'newtask':return nativeComposerOperation(text,s)===op;
    case 'start':return s.state.canStart;
    case 'stop':return s.state.canStop;
    case 'close':return s.state.canClose;
    case 'reclaim':return s.kind==='manual'&&s.state.canReclaim;
    case 'graph':return s.kind==='coordinator'&&s.canControlGraph===true;
    case 'resident':return s.kind==='coordinator'&&s.canControlResident===true;
    case 'refresh':return true;
    case 'more':return s.hasMore;
  }
}

@Injectable()
export class NativeResearchStore {
 private readonly owner=inject(NATIVE_RESEARCH_OWNER,{optional:true});
 private readonly destroyRef=inject(DestroyRef);
 private readonly glyph=inject(NATIVE_RESEARCH_GLYPH,{optional:true})??((name:string)=>'icons/'+name+'.svg');
 private readonly snapshot=signal<NativeResearchView|null>(null);
 private readonly draft=signal('');
 private readonly pending=signal<Pending|null>(null);
 private readonly unavailable=signal(false);
 private readonly rejected=signal(false);
 private readonly summaryOpen=signal(true);
 private readonly progressOpen=signal(false);
 private readonly renderGeneration=signal(0);
 private started=false;private destroyed=false;private composing=false;private edit=0;
 private scrollTop=0;private nearBottom=true;private lastRendered=-1;
 // Native rows have no stable backend ID; this cache reuses only the
 // matching actual index/human/completeness/text, never invented task IDs.
 private readonly projected=signal<readonly {index:number;human:boolean;text:string;complete:boolean;blocks:ReturnType<typeof projectMessageBlocks>}[]>([]);
 private readonly live=computed(()=>{const t=this.snapshot()?.state.activeText;return t?projectMessageBlocks(t,true):null;});
 readonly view=computed(()=>{
   const s=this.snapshot(),p=this.pending(),text=this.draft(),en=s?.locale==='en-US',l=labels(en),ready=!!s&&!!this.owner&&!this.unavailable();
   const busy=!!s?.busy||!!p,permit=(op:NativeResearchOperation)=>ready&&!!s&&(!p||p.uncertain&&op==='refresh')&&allowed(s,op,text);
   const submit=s?nativeComposerOperation(text,s):undefined,invalid=isReservedNewTaskCommand(text)&&!isNewTaskCommand(text);
   const operation:NativeResearchOperation=s?.state.canStop?'stop':submit??'send';
   const todos=s?.todos??[],valid=todos.filter(x=>x.status!=='invalidated'),done=valid.filter(x=>x.status==='done').length;
   const complete=valid.length>0&&done===valid.length,current=valid.find(x=>x.status==='running')??valid.find(x=>x.status==='pending')??valid.filter(x=>x.status==='done').at(-1);
   return {l,ready,loading:!s&&!!this.owner&&!this.unavailable(),scope:s?{revision:s.revision}:null,busy,renderGeneration:this.renderGeneration(),
      title:s?.title??'',roleIcon:s?this.glyph('agent-'+s.role):'',summary:s?.summary,summaryOpen:this.summaryOpen(),
      summaryIcon:this.glyph(this.summaryOpen()?'chevron-down':'chevron-right'),refreshIcon:this.glyph('refresh'),graphIcon:this.glyph('chain'),residentIcon:this.glyph('agent-verifier'),
      closeIcon:this.glyph('close'),progressIcon:this.glyph('list'),checkIcon:this.glyph('check'),chevronIcon:this.glyph('chevron-down'),
      graphVisible:s?.canControlGraph===true,residentVisible:s?.canControlResident===true,reclaimVisible:s?.kind==='manual',
      canGraph:permit('graph'),canResident:permit('resident'),canReclaim:permit('reclaim'),canRefresh:permit('refresh'),
      connectionOperation:s?.state.canStart?'start' as const:'close' as const,connectionVisible:!!(s?.state.canStart||s?.state.canClose),connectionLabel:s?.state.canStart?l.connect:l.close,canConnectOrClose:permit(s?.state.canStart?'start':'close'),
      todos:todos.map((r,index)=>({index,title:r.title,status:r.status,done:r.status==='done',label:r.status==='done'?l.done:r.status==='pending'?l.waiting:r.status==='running'?l.running:l.invalidated,
        timing:[[l.start,date(r.startMs,s?.locale??'zh-CN')],[l.end,date(r.endMs,s?.locale??'zh-CN')],[l.invalidatedTime,date(r.invalidatedMs,s?.locale??'zh-CN')]].filter(x=>x[1]!==undefined).map(x=>x.join(' ')).join('  ')})),
      progressOpen:this.progressOpen(),progressVisible:todos.length>0,progressCount:done+'/'+valid.length,progressCurrent:complete?l.all:current?.title??'',progressComplete:complete,progressRatio:valid.length?100*done/valid.length:0,
      messages:this.projected(),live:this.live(),livePartial:!!s?.state.previewTruncated,historyIssue:s?.historyIssue?l[s.historyIssue]:'',manual:s?.kind==='manual',
      empty:!!s&&!s.messages.length&&!s.state.activeText&&!s.historyIssue?(s.state.canStart?l.connectFirst:l.empty):'',
      moreVisible:!!s?.hasMore,canMore:permit('more'),readOnly:!ready||!!s?.state.archiveFailed||!!s?.replacementOutcome,draft:text,invalid,
      placeholder:s?.canReplaceTask?l.replacementInput:l.input,
      hint:invalid?l.invalid:isReservedNewTaskCommand(text)&&!submit&&!busy?l.denied:s?.canReplaceTask?l.replacementHint:s?.state.canSend?l.hint:'',
      operation,sendIcon:this.glyph(operation==='stop'?'stop':'send'),sendLabel:operation==='stop'?l.stop:operation==='newtask'?l.newtask:l.send,canSendOrStop:(operation==='stop'||!!submit)&&permit(operation),
      phase:s?phaseLabel(s.state,s.locale,l):'',replacement:s?.replacementOutcome==='applied'?l.applied:s?.replacementOutcome==='uncertain'?l.uncertainReplacement:'',
      reclaim:s?.state.reclaim?l[s.state.reclaim]:'',feedback:p?.uncertain?l.uncertain:p?l.pending:this.rejected()?l.notSent:'',
   };
 });
 constructor(){this.destroyRef.onDestroy(()=>{this.destroyed=true;this.snapshot.set(null);this.pending.set(null);this.draft.set('');this.projected.set([]);});}
 start():void{
   if(this.started||this.destroyed||!this.owner)return;this.started=true;
   const unsubscribe=this.owner.subscribe?.(raw=>this.receive(raw));if(unsubscribe)this.destroyRef.onDestroy(unsubscribe);
   try{if(this.owner.send({version:1,type:'nativeResearch.ready'})===false)this.unavailable.set(true);}catch{this.unavailable.set(true);}
 }
 receive(raw:unknown):boolean{
   if(this.destroyed)return false;
   let next:NativeResearchView|undefined;try{next=decodeNativeResearchView(structuredClone(raw));}catch{return false;}
   if(!next)return false;
   const old=this.snapshot(),p=this.pending();
   if(old&&(next.revision<old.revision||next.kind!==old.kind||next.role!==old.role||next.locale!==old.locale))return false;
   if(old?.replacementOutcome&&next.replacementOutcome!==old.replacementOutcome)return false;
   if(old&&next.revision===old.revision&&contentKey(old)!==contentKey(next))return false;
   if(p&&next.busy&&next.revision>=p.revision&&!p.acknowledged)this.pending.set({...p,acknowledged:true});
   if(p&&!next.busy&&(next.revision>p.revision||p.acknowledged)){
     // Native owner returns the exact admitted text, not a speculative
     // delivery acknowledgement; never erase a draft edited since sending.
     const admitted=next.revision>p.revision&&(p.operation==='send'?next.clearDraft===p.text:p.operation==='newtask'&&next.replacementOutcome==='applied'&&next.clearDraft==='/newtask');
     if(admitted&&this.edit===p.edit&&this.draft()===p.text){this.draft.set('');this.edit++;}
     if((p.operation==='send'||p.operation==='newtask')&&!admitted)this.rejected.set(true);
     this.pending.set(null);
   }
   this.snapshot.set(next);this.unavailable.set(false);
   const prior=this.projected();
   const projected=next.messages.map((m,index)=>{const item=prior[index];return item&&item.human===m.human&&item.text===m.text&&item.complete===m.complete?item:{index,...m,blocks:projectMessageBlocks(m.text,!m.human)};});
   if(projected.length!==prior.length||projected.some((m,i)=>m!==prior[i]))this.projected.set(projected);
   this.renderGeneration.update(g=>g+1);return true;
 }
 editDraft(value:string):void{if(!this.view().readOnly&&this.draft()!==value){this.draft.set(value);this.edit++;this.rejected.set(false);}}
 composition(active:boolean):void{this.composing=active;}
 private exact(expected:NativeResearchScope|null):NativeResearchView|null{const v=this.snapshot();return !this.destroyed&&v&&expected?.revision===v.revision?v:null;}
 toggleSummary(expected:NativeResearchScope|null){if(this.exact(expected)?.summary)this.summaryOpen.update(v=>!v);}
 toggleProgress(expected:NativeResearchScope|null){if(this.exact(expected)?.todos?.length)this.progressOpen.update(v=>!v);}
 dispatch(expected:NativeResearchScope|null,operation:NativeResearchOperation):boolean{
   const s=this.exact(expected),owner=this.owner,p=this.pending(),text=this.draft();
   if(!s||!owner||this.unavailable()||p&&!(p.uncertain&&operation==='refresh')||!allowed(s,operation,text)||((operation==='send'||operation==='newtask')&&this.composing))return false;
   const intent=decodeNativeResearchIntent({version:1,type:'nativeResearch.intent',revision:s.revision,operation,...(operation==='send'?{text}:{})});
   if(!intent)return false;
   const receipt:Pending={revision:s.revision,operation,text,edit:this.edit,acknowledged:false,uncertain:false};
   this.pending.set(receipt);this.rejected.set(false);
   try{if(owner.send(intent)===false){if(this.pending()===receipt)this.pending.set(p);this.rejected.set(true);return false;}return true;}
   catch{if(this.pending()===receipt)this.pending.set({...receipt,uncertain:true});return false;}
 }
 submitKey(event:KeyboardEvent,expected:NativeResearchScope|null):void{
   if(event.isComposing||this.composing||event.keyCode===229||event.key!=='Enter'||!(event.ctrlKey||event.metaKey))return;
   const s=this.exact(expected),op=s&&nativeComposerOperation(this.draft(),s);
   event.preventDefault();
   if(op)this.dispatch(expected,op);
 }
 captureScroll(viewport:HTMLElement):void{this.scrollTop=viewport.scrollTop;this.nearBottom=viewport.scrollHeight-viewport.clientHeight-viewport.scrollTop<48;}
 reconcileScroll(viewport:HTMLElement,generation:number):void{
   if(generation===this.lastRendered)return;this.lastRendered=generation;
   viewport.scrollTop=this.nearBottom?viewport.scrollHeight:this.scrollTop;
 }
}
