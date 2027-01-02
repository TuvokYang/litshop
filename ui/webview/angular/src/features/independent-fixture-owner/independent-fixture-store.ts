import {DestroyRef,Injectable,computed,inject,signal} from '@angular/core';
import {decodeIndependentFixtureView,decodeIndependentFixtureControl,validFixtureInput,type IndependentFixtureControl,type IndependentFixtureView} from '../../../../src/independent-agent-contract.js';
import {appendStandaloneHistory,type StandaloneHistory} from '../../../../src/chat-history-assembly.js';
import {projectMessageBlocks} from '../../shared/message-content/message-blocks';
import {INDEPENDENT_FIXTURE_PORT,FixtureHttpError,decodeFixtureReceipt} from './independent-fixture-port';

const phases={disconnected:'未连接',opening:'连接中',ready:'就绪',running:'运行中',closing:'关闭中',closed:'已关闭',failed:'失败'} as const;
interface Scope{readonly viewId:string;readonly chatId:string;readonly catalogRevision:string}
function assemble(next:IndependentFixtureView):StandaloneHistory|undefined{
 try{let h:StandaloneHistory|undefined;for(const p of next.history)h=appendStandaloneHistory(h,p);
  return h&&!h.next&&h.messages.length===h.summary.messageCount&&h.messages.every(m=>m.complete)?h:undefined;
 }catch{return undefined;}
}
const equalMessage=(a:StandaloneHistory['messages'][number],b:StandaloneHistory['messages'][number])=>a.messageIndex===b.messageIndex&&a.human===b.human&&a.text===b.text&&a.complete===b.complete;
function historyExtends(prior:StandaloneHistory,next:StandaloneHistory):boolean{
 if(prior.summary.id!==next.summary.id||BigInt(next.summary.revision)<BigInt(prior.summary.revision)||next.summary.messageCount<prior.summary.messageCount)return false;
 if(prior.summary.revision===next.summary.revision&&(JSON.stringify(prior.summary)!==JSON.stringify(next.summary)||prior.messages.length!==next.messages.length))return false;
 return prior.messages.every((m,i)=>!!next.messages[i]&&equalMessage(m,next.messages[i]!));
}
function phase(s:IndependentFixtureView):string{return phases[s.phase]+(s.archiveFailed?' · 记录失败':s.outcome==='cancelled'?' · 已暂停':s.outcome==='cancelled_before_dispatch'?' · 发送前取消':s.phase==='closed'?' · 已保留历史':'');}
function eligible(s:IndependentFixtureView,operation:IndependentFixtureControl['operation'],text:string):boolean{
 return operation==='start'?s.canStart:operation==='send'?s.canSend&&validFixtureInput(text):operation==='stop'?s.canStop:s.canClose;
}

/** Single test-fixture owner. All projection, exact dispatch and polling
 * reside here. This service is never injected into ordinary/native chat. */
@Injectable()
export class IndependentFixtureStore{
 private readonly port=inject(INDEPENDENT_FIXTURE_PORT,{optional:true});
 private readonly lifetime=inject(DestroyRef);
 private readonly fixture=signal<IndependentFixtureView|null>(null);
 private readonly history=signal<StandaloneHistory|null>(null);
 private readonly draft=signal('');
 private readonly reading=signal(false);
 private readonly controlling=signal(false);
 private readonly failure=signal('');
 private readonly feedback=signal('');
 private readonly connected=signal(!!this.port);
 private readonly renderGeneration=signal(0);
 private timer?:ReturnType<typeof setTimeout>;private retired=false;private started=false;private composing=false;private edit=0;
 private readonly seen=new Set<string>();
 private scroll=0;private follow=true;private lastRender=-1;
 private readonly messages=computed(()=>this.history()?.messages.map(m=>({...m,blocks:projectMessageBlocks(m.text,!m.human)}))??[]);
 private readonly live=computed(()=>{const text=this.fixture()?.activeText;return text?projectMessageBlocks(text,true):null;});
 readonly view=computed(()=>{
  const f=this.fixture(),h=this.history(),draft=this.draft(),busy=this.reading()||this.controlling(),ready=!!f&&!!h&&!!this.port&&this.connected()&&!this.failure();
  const scope=f&&h?{viewId:f.viewId,chatId:h.summary.id,catalogRevision:h.summary.revision}:null;
  const operation=f?.canStop?'stop' as const:'send' as const;
  return {scope,ready,busy,renderGeneration:this.renderGeneration(),hasOwner:!!this.port&&this.connected(),
   title:h?.summary.title??'独立会话',workspace:h?.summary.workspaceReady?'workspace/':'工作区失联',messages:this.messages(),live:this.live(),draft,
   phase:this.failure()||(f?phase(f):this.port?'正在读取状态':'需要独立验收会话'),feedback:this.feedback(),
   readOnly:!ready||!!f?.archiveFailed,canRefresh:ready&&!busy,connectionOperation:f?.canStart?'start' as const:'close' as const,
   connectionLabel:f?.canStart?'连接':'关闭',canConnectOrClose:ready&&!busy&&!!(f?.canStart||f?.canClose),
   operation,sendLabel:operation==='stop'?'暂停':'发送',sendIcon:operation==='stop'?'icons/stop.svg':'icons/send.svg',
   canSend:ready&&!busy&&!!f&&eligible(f,operation,draft),hint:f?.canSend?'Ctrl+Enter 发送':'',
  };
 });
 constructor(){this.lifetime.onDestroy(()=>this.dispose());}
 start():void{if(this.started||this.retired||!this.port)return;this.started=true;void this.refresh();}
 private apply(raw:unknown):boolean{
  if(this.retired)return false;
  let next:IndependentFixtureView|undefined;try{next=decodeIndependentFixtureView(structuredClone(raw));}catch{return false;}
  if(!next||this.seen.has(next.viewId))return false;const h=assemble(next),old=this.history(),prior=this.fixture();
  if(!h||old&&!historyExtends(old,h)||prior?.epoch&&next.epoch!==prior.epoch&&(!prior.workerReaped||!next.epoch))return false;
  this.seen.add(next.viewId);while(this.seen.size>256){const first=this.seen.values().next().value;if(first===undefined)break;this.seen.delete(first);}
  this.fixture.set(next);if(!old||JSON.stringify(old.summary)!==JSON.stringify(h.summary)||old.messages.length!==h.messages.length)this.history.set(h);
  this.renderGeneration.update(x=>x+1);return true;
 }
 private stopTimer(){if(this.timer!==undefined)clearTimeout(this.timer);this.timer=undefined;}
 private schedule(){this.stopTimer();const f=this.fixture();if(!this.retired&&!this.failure()&&!this.reading()&&!this.controlling()&&f&&['opening','running','closing'].includes(f.phase))this.timer=setTimeout(()=>{this.timer=undefined;void this.refresh();},150);}
 private fail(message:string){this.failure.set(message);this.stopTimer();this.retired=true;this.connected.set(false);this.port?.dispose();}
 private async read():Promise<boolean>{
  if(this.retired||!this.port)return false;
  try{const v=await this.port.status();return this.apply(v);}catch{return false;}
 }
 async refresh(expected?:Scope|null):Promise<boolean>{
  if(this.retired||!this.port||this.reading()||this.controlling()||expected!==undefined&&!this.exact(expected))return false;
  this.stopTimer();this.reading.set(true);
  try{const ok=await this.read();if(!ok&&!this.retired)this.fail('状态不可用');return ok;}
  finally{this.reading.set(false);this.schedule();}
 }
 private exact(expected:Scope|null):IndependentFixtureView|null{
  const f=this.fixture(),h=this.history();
  return !this.retired&&f&&h&&expected&&expected.viewId===f.viewId&&expected.chatId===h.summary.id&&expected.catalogRevision===h.summary.revision?f:null;
 }
 editDraft(text:string):void{if(!this.view().readOnly&&this.draft()!==text){this.draft.set(text);this.edit++;this.feedback.set('');}}
 composition(active:boolean){if(!this.retired)this.composing=active;}
 keydown(expected:Scope|null,event:KeyboardEvent):void{
  if(event.key!=='Enter'||!(event.metaKey||event.ctrlKey)||this.composing||event.isComposing||event.keyCode===229)return;
  event.preventDefault();void this.dispatch(expected,'send');
 }
 async dispatch(expected:Scope|null,operation:IndependentFixtureControl['operation']):Promise<boolean>{
  const f=this.exact(expected),port=this.port,text=this.draft(),edit=this.edit;
  if(!f||!port||this.reading()||this.controlling()||!eligible(f,operation,text)||operation==='send'&&this.composing)return false;
  const command=decodeIndependentFixtureControl({viewId:f.viewId,operation,...(operation==='send'?{text}:{})});if(!command)return false;
  this.stopTimer();this.controlling.set(true);this.feedback.set('');
  try{
   const receipt=decodeFixtureReceipt(await port.control(command),operation);
   if(this.retired)return false;
   if(!receipt)throw new FixtureHttpError(503);
   if(operation==='send'&&this.edit===edit&&this.draft()===text){this.draft.set('');this.edit++;}
   if(!receipt.historyPersisted){this.fail('操作已受理，历史记录失败；请勿重发');return false;}
   if(!await this.read()){if(!this.retired)this.fail('操作已受理，状态不可用；请勿重发');return false;}
   return true;
  }catch(e){
   if(this.retired)return false;
   // Only definite admission rejection is safe to refresh. Never replay
   // the old command against the new viewId, even if the draft still matches.
   if(e instanceof FixtureHttpError&&(e.status===400||e.status===409)){if(await this.read())this.feedback.set('状态已更新，请重试');else if(!this.retired)this.fail('状态不可用');}
   else this.fail('操作结果未确认；请勿重发');return false;
  }finally{this.controlling.set(false);this.schedule();}
 }
 recordScroll(viewport:HTMLElement):void{this.scroll=viewport.scrollTop;this.follow=viewport.scrollHeight-viewport.clientHeight-viewport.scrollTop<48;}
 reconcileScroll(viewport:HTMLElement,generation:number):void{if(generation===this.lastRender)return;this.lastRender=generation;viewport.scrollTop=this.follow?viewport.scrollHeight:this.scroll;}
 dispose():void{this.retired=true;this.stopTimer();this.connected.set(false);this.port?.dispose();this.fixture.set(null);this.history.set(null);this.draft.set('');this.seen.clear();}
}
