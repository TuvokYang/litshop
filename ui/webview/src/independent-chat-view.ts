// The ordinary conversation is not a StudyProject and cannot reuse a fake
// research snapshot. This view draws only durable catalog text, not a live
// ACP provider or speculative historical helper status.
import type {IndependentChatCursor,IndependentChatHistory,IndependentChatSummary} from './browser-host.js';
import {renderConversationBody} from './research-view.js';
import {validNativeInput,type NativeIndependentState} from './native-independent-contract.js';
import {NativeTaskController,decodeNativeTaskSelection,type NativeTaskPort} from './native-task-port.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
export {appendStandaloneHistory} from './chat-history-assembly.js';
export type {StandaloneHistory,StandaloneMessage} from './chat-history-assembly.js';
import type {StandaloneHistory} from './chat-history-assembly.js';
const size=(s:string)=>new TextEncoder().encode(s).length;
const validFixtureInput=(v:string)=>!!v.trim()&&size(v)<=4096&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(v);
export interface StandaloneLiveControls {state:NativeIndependentState;native?:boolean;busy:boolean;dispatch:(operation:'start'|'send'|'stop'|'close',text?:string)=>void}
export class IndependentChatView{
 private draft='';
 private nativeTask?:NativeTaskController;
 private nativeHistory?:StandaloneHistory;
 /** Explicit physical host injection only. Existing synthetic/VS Code live
  * controls remain their own typed host and cannot share this action lane. */
 attachNativeTaskPort(port:NativeTaskPort):boolean{
  if(this.nativeTask)return false;
  this.nativeTask=new NativeTaskController(port,()=>{if(this.nativeHistory)this.render(this.nativeHistory,true)});
  if(this.nativeHistory)this.render(this.nativeHistory,true);return true
 }
 detachNativeTaskPort(){this.nativeTask?.dispose();this.nativeTask=undefined;if(this.nativeHistory)this.render(this.nativeHistory,true)}
 applyNativeTaskSnapshot(value:unknown){return this.nativeTask?.apply(value)??false}
 clearNativeTaskSnapshot(){this.nativeTask?.invalidate()}
 selectNativeTask(){return this.nativeTask?.select()??Promise.resolve(false)}
 clearDraft(exact:string){if(this.draft===exact)this.draft='';}
 private root=el('section','research-view mock-chat independent-chat');
 constructor(mount:HTMLElement,private readonly locale:'zh-CN'|'en-US',private readonly callbacks:{more:()=>void;refresh:()=>void}){mount.replaceChildren(this.root);}
 private label(zh:string,en:string){return this.locale==='en-US'?en:zh}
 private nativePhase(s:NativeIndependentState){
  if(s.archiveFailed)return this.label('记录失败，请勿重发','History write failed; do not resend');
  if(s.outcome==='cancelled'||s.outcome==='cancelled_before_dispatch')return this.label('已暂停','Paused');
  const labels={disconnected:['未连接','Disconnected'],opening:['连接中','Connecting'],ready:['就绪','Ready'],running:['运行中','Running'],closing:['关闭中','Closing'],closed:['已关闭','Closed'],failed:['失败','Failed']} as const;
  const [zh,en]=labels[s.phase];return this.label(zh,en);
 }
 private icon(name:string){const image=el('img','glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 render(history:StandaloneHistory,keepScroll=false,live?:StandaloneLiveControls){
  const oldScroll=this.root.querySelector<HTMLElement>('.conversation'),scroll=oldScroll?.scrollTop??0,nearBottom=!oldScroll||oldScroll.scrollHeight-oldScroll.clientHeight-scroll<48;
  const oldInput=this.root.querySelector('textarea'),focused=oldInput!==null&&document.activeElement===oldInput,selection=focused?[oldInput.selectionStart,oldInput.selectionEnd,oldInput.selectionDirection] as const:undefined;
  const {summary,messages,next}=history;
  if(!live){this.nativeHistory=history;this.nativeTask?.bind(decodeNativeTaskSelection({kind:'independent',chatId:summary.id,catalogRevision:summary.revision}));}
  else{this.nativeHistory=undefined;this.nativeTask?.bind(undefined)}
  const task=!live?this.nativeTask?.ui(this.locale):undefined;
  const title=summary.title||this.label('新对话','New conversation');
  const header=el('header','independent-chat-header');header.append(this.icon('chat'),el('span','independent-chat-title',title));
  const workspace=el('span','independent-chat-workspace');workspace.append(this.icon('folder'),el('span','',summary.workspaceReady?'workspace/':this.label('工作区失联','Workspace unavailable')));header.append(workspace);
  const refresh=el('button','iconbtn ghost');refresh.type='button';refresh.title=this.label('刷新对话记录','Refresh conversation history');refresh.setAttribute('aria-label',refresh.title);refresh.append(this.icon('refresh'));refresh.onclick=this.callbacks.refresh;header.append(refresh);
  if(task){
   // Only the real native held disconnected actor can offer its existing
   // model chooser. The same header control requests review, never launches.
   const connect=task.canConnect,label=connect?this.label('连接','Connect'):this.label('关闭','Close');
   const action=el('button','ghost',label);action.type='button';action.setAttribute('aria-label',label);action.disabled=!task.canConnect&&!task.canClose;
   action.onclick=()=>{if(!task.isCurrent())return;if(connect&&task.canConnect)task.onIntent('connect');else if(!connect&&task.canClose)task.onIntent('close')};header.append(action);
  }
  if(live){const a=el('button','ghost',live.state.canStart?this.label('连接','Connect'):this.label('关闭','Close'));a.type='button';a.disabled=live.busy||(!live.state.canStart&&!live.state.canClose);a.onclick=()=>live.dispatch(live.state.canStart?'start':'close');header.append(a);}
  const pane=el('div','conversation-pane'),conversation=el('div','conversation');
  if(!messages.length){
   const empty=el('div','empty-chat'),symbol=el('span','chat-symbol');symbol.append(this.icon('chat'));
   empty.append(symbol,el('div','independent-chat-empty-title',title),el('p','',this.label('还没有对话记录','No saved conversation messages')));conversation.append(empty);
  }
  for(const message of messages){
   const card=el('article','message '+(message.human?'human':'api-result'));
   card.setAttribute('aria-label',message.human?this.label('用户消息','User message'):this.label('API 回复','API response'));
   const text=el('div','message-body');renderConversationBody(text,message.text);card.append(text);
   if(!message.complete)card.append(el('small','independent-chat-partial',this.label('此消息尚未加载完整','Message continues in the next page')));
   conversation.append(card);
  }
  if(live?.state.activeText){const card=el('article','message api-result');card.setAttribute('aria-label',this.label('正在回复','Live response'));const body=el('div','message-body');renderConversationBody(body,live.state.activeText);card.append(body);if(live.state.previewTruncated)card.append(el('small','independent-chat-partial',this.label('预览部分内容，完整记录完成后查看','Partial live preview; full record after completion')));conversation.append(card);}
  if(next){const more=el('button','ghost independent-chat-more',this.label('加载后续记录','Load more history'));more.type='button';more.onclick=this.callbacks.more;conversation.append(more);}
  pane.append(conversation);
  const shell=el('div','composer-shell'+(live||task?'':' independent-chat-unavailable')),composer=el('div','composer');
  const input=el('textarea');input.rows=3;input.setAttribute('aria-label',live||task?this.label('对话输入','Conversation input'):this.label('在桌面端连接 Agent 后输入','Connect an Agent in the desktop app to enter a message'));
  if(task||live){
   // One existing independent composer shell for both actual host lanes.
   // Desktop task rights never manufacture NativePhase or optimistic history.
   const canStop=task?task.canStop:!!live?.state.canStop,canSend=task?task.canSend:!!live?.state.canSend;
   const busy=task?task.busy:!!live?.busy,canStart=()=>task?task.isCurrent():!!live&&!live.busy;
   input.value=task?task.draft:this.draft;input.maxLength=task?128*1024:live?.native?448*1024:4096;
   input.placeholder=this.label('输入消息','Enter message');input.readOnly=task?task.readOnly:!!live?.state.archiveFailed;
   const actions=el('div','composer-input-actions'),hint=el('span','composer-hint',task?task.statusHint:canSend?'Ctrl+Enter '+this.label('发送','Send'):''),spacer=el('span','spacer');
   const send=el('button','iconbtn ghost');send.type='button';send.title=canStop?this.label('暂停','Stop'):this.label('发送','Send');send.setAttribute('aria-label',send.title);send.append(this.icon(canStop?'stop':'send'));
   const valid=(value:string)=>task?!!task.operation(value):(live?.native?validNativeInput(value):validFixtureInput(value));
   const update=()=>{send.disabled=!canStart()||busy||(canStop?false:!canSend||!valid(input.value));};
   let composing=false;input.addEventListener?.('compositionstart',()=>{composing=true});input.addEventListener?.('compositionend',()=>{composing=false;update()});
   const submit=()=>{if(!composing&&canStart()&&!busy&&canSend&&valid(input.value)){if(task)task.onIntent('send',input.value);else live?.dispatch('send',input.value)}};
   input.oninput=()=>{if(task)task.onDraft(input.value);else this.draft=input.value;update()};input.onkeydown=e=>{if(!composing&&!e.isComposing&&e.keyCode!==229&&(e.ctrlKey||e.metaKey)&&e.key==='Enter'){e.preventDefault();submit()}};
   send.onclick=()=>{if(canStart()&&canStop&&!busy){if(task)task.onIntent('stop');else live?.dispatch('stop')}else submit()};update();
   actions.append(hint,spacer,send);composer.append(input,actions);
   const toolbar=el('div','composer-toolbar');toolbar.append(el('span','toolbar-stats',task?'':live?.native?this.nativePhase(live.state):this.label('固定 ACP 验收 · 非真实模型','Fixed ACP fixture · not a real model')));shell.append(composer,toolbar);
  }else{
   input.disabled=true;const caption=el('div','independent-chat-connect',this.label('在桌面端连接 Agent','Connect an Agent in the desktop app'));composer.append(input,caption);shell.append(composer);
  }
  this.root.replaceChildren(header,pane,shell);
  if((live||task)&&focused&&!input.readOnly){input.focus({preventScroll:true});if(selection)input.setSelectionRange(...selection)}
  if(keepScroll&&(!(live||task)||!nearBottom))conversation.scrollTop=scroll;
  else if(!next)conversation.scrollTop=conversation.scrollHeight;

 }
}
