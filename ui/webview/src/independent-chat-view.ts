// The ordinary conversation is not a StudyProject and cannot reuse a fake
// research snapshot. This view draws only durable catalog text, not a live
// ACP provider or speculative historical helper status.
import type {IndependentChatCursor,IndependentChatHistory,IndependentChatSummary} from './browser-host.js';
import {renderConversationBody} from './research-view.js';
import {validNativeInput,type NativeIndependentState} from './native-independent-contract.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
export type StandaloneMessage={messageIndex:number;human:boolean;text:string;complete:boolean};
export interface StandaloneHistory {summary:IndependentChatSummary;messages:StandaloneMessage[];next?:IndependentChatCursor;byteLength:number}
const size=(s:string)=>new TextEncoder().encode(s).length;
const validFixtureInput=(v:string)=>!!v.trim()&&size(v)<=4096&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(v);
export function appendStandaloneHistory(previous:StandaloneHistory|undefined,page:IndependentChatHistory):StandaloneHistory{
 if(previous&&(previous.summary.id!==page.summary.id||previous.summary.revision!==page.summary.revision||!previous.next))throw Error('Conversation revision changed');
 const messages=previous?.messages.map(m=>({...m}))??[];let byteLength=previous?.byteLength??0;
 for(const chunk of page.chunks){
  const last=messages.at(-1);
  if(chunk.byteOffset===0){
   if(last&&(!last.complete||last.messageIndex+1!==chunk.messageIndex)||!last&&chunk.messageIndex!==0)throw Error('Conversation chunk sequence differs');
   messages.push({messageIndex:chunk.messageIndex,human:chunk.human,text:chunk.text,complete:chunk.messageComplete});
  }else{
   if(!last||last.complete||last.messageIndex!==chunk.messageIndex||last.human!==chunk.human||size(last.text)!==chunk.byteOffset)throw Error('Conversation chunk continuation differs');
   last.text+=chunk.text;last.complete=chunk.messageComplete;
  }
  byteLength+=size(chunk.text);if(byteLength>2*1024*1024||messages.length>8192)throw Error('Conversation history exceeds display limit');
 }
 return {summary:page.summary,messages,byteLength,...(page.next?{next:page.next}:{})};
}
export interface StandaloneLiveControls {state:NativeIndependentState;native?:boolean;busy:boolean;dispatch:(operation:'start'|'send'|'stop'|'close',text?:string)=>void}
export class IndependentChatView{
 private draft='';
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
  const oldInput=this.root.querySelector('textarea'),focused=oldInput!==null&&document.activeElement===oldInput,selection=focused?[oldInput.selectionStart,oldInput.selectionEnd] as const:undefined;
  const {summary,messages,next}=history;
  const title=summary.title||this.label('新对话','New conversation');
  const header=el('header','independent-chat-header');header.append(this.icon('chat'),el('span','independent-chat-title',title));
  const workspace=el('span','independent-chat-workspace');workspace.append(this.icon('folder'),el('span','',summary.workspaceReady?'workspace/':this.label('工作区失联','Workspace unavailable')));header.append(workspace);
  const refresh=el('button','iconbtn ghost');refresh.type='button';refresh.title=this.label('刷新对话记录','Refresh conversation history');refresh.setAttribute('aria-label',refresh.title);refresh.append(this.icon('refresh'));refresh.onclick=this.callbacks.refresh;header.append(refresh);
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
  const shell=el('div','composer-shell'+(live?'':' independent-chat-unavailable')),composer=el('div','composer');
  const input=el('textarea');input.rows=3;input.setAttribute('aria-label',live?this.label('对话输入','Conversation input'):this.label('在桌面端连接 Agent 后输入','Connect an Agent in the desktop app to enter a message'));
  if(live){
   input.value=this.draft;input.maxLength=live.native?448*1024:4096;input.placeholder=this.label('输入消息','Enter message');input.readOnly=live.state.archiveFailed;
   const actions=el('div','composer-input-actions'),hint=el('span','composer-hint',live.state.canSend?'Ctrl+Enter '+this.label('发送','Send'):''),spacer=el('span','spacer');
   const send=el('button','iconbtn ghost');send.type='button';send.title=live.state.canStop?this.label('暂停','Stop'):this.label('发送','Send');send.setAttribute('aria-label',send.title);send.append(this.icon(live.state.canStop?'stop':'send'));
   const valid=live.native?validNativeInput:validFixtureInput;
   const update=()=>{send.disabled=live.busy||(live.state.canStop?false:!live.state.canSend||!valid(input.value));};
   const submit=()=>{if(!live.busy&&live.state.canSend&&valid(input.value))live.dispatch('send',input.value)};
   input.oninput=()=>{this.draft=input.value;update()};input.onkeydown=e=>{if((e.ctrlKey||e.metaKey)&&e.key==='Enter'){e.preventDefault();submit()}};
   send.onclick=()=>live.state.canStop&&!live.busy?live.dispatch('stop'):submit();update();
   actions.append(hint,spacer,send);composer.append(input,actions);
   const toolbar=el('div','composer-toolbar');toolbar.append(el('span','toolbar-stats',live.native?this.nativePhase(live.state):this.label('固定 ACP 验收 · 非真实模型','Fixed ACP fixture · not a real model')));shell.append(composer,toolbar);
  }else{
   input.disabled=true;const caption=el('div','independent-chat-connect',this.label('在桌面端连接 Agent','Connect an Agent in the desktop app'));composer.append(input,caption);shell.append(composer);
  }
  this.root.replaceChildren(header,pane,shell);
  if(live&&focused&&!input.readOnly){input.focus({preventScroll:true});if(selection)input.setSelectionRange(...selection)}
  if(keepScroll&&(!live||!nearBottom))conversation.scrollTop=scroll;
  else if(!next)conversation.scrollTop=conversation.scrollHeight;

 }
}
