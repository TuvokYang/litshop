// The ordinary conversation is not a StudyProject and cannot reuse a fake
// research snapshot. This view draws only durable catalog text, not a live
// ACP provider or speculative historical helper status.
import type {IndependentChatCursor,IndependentChatHistory,IndependentChatSummary} from './browser-host.js';
import {renderConversationBody} from './research-view.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
export type StandaloneMessage={messageIndex:number;human:boolean;text:string;complete:boolean};
export interface StandaloneHistory {summary:IndependentChatSummary;messages:StandaloneMessage[];next?:IndependentChatCursor;byteLength:number}
const size=(s:string)=>new TextEncoder().encode(s).length;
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
export class IndependentChatView{
 private root=el('section','research-view mock-chat independent-chat');
 constructor(mount:HTMLElement,private readonly locale:'zh-CN'|'en-US',private readonly callbacks:{more:()=>void;refresh:()=>void}){mount.replaceChildren(this.root);}
 private label(zh:string,en:string){return this.locale==='en-US'?en:zh}
 private icon(name:string){const image=el('img','glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 render(history:StandaloneHistory,keepScroll=false){
  const scroll=this.root.querySelector<HTMLElement>('.conversation')?.scrollTop??0,{summary,messages,next}=history;
  const title=summary.title||this.label('新对话','New conversation');
  const header=el('header','independent-chat-header');header.append(this.icon('chat'),el('span','independent-chat-title',title));
  const workspace=el('span','independent-chat-workspace');workspace.append(this.icon('folder'),el('span','',summary.workspaceReady?'workspace/':this.label('工作区失联','Workspace unavailable')));header.append(workspace);
  const refresh=el('button','iconbtn ghost');refresh.type='button';refresh.title=this.label('刷新对话记录','Refresh conversation history');refresh.setAttribute('aria-label',refresh.title);refresh.append(this.icon('refresh'));refresh.onclick=this.callbacks.refresh;header.append(refresh);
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
  if(next){const more=el('button','ghost independent-chat-more',this.label('加载后续记录','Load more history'));more.type='button';more.onclick=this.callbacks.more;conversation.append(more);}
  pane.append(conversation);
  // The preview owner exposes no live ACP session. Preserve the approved 780px
  // composer footprint but do not accept text or imply a send took place.
  const shell=el('div','composer-shell independent-chat-unavailable'),composer=el('div','composer');
  const input=el('textarea');input.rows=3;input.disabled=true;input.setAttribute('aria-label',this.label('在桌面端连接 Agent 后输入','Connect an Agent in the desktop app to enter a message'));
  const caption=el('div','independent-chat-connect',this.label('在桌面端连接 Agent','Connect an Agent in the desktop app'));
  composer.append(input,caption);shell.append(composer);
  this.root.replaceChildren(header,pane,shell);
  if(keepScroll)conversation.scrollTop=scroll;
  else if(!next)conversation.scrollTop=conversation.scrollHeight;
 }
}
