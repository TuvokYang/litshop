/** Legacy DOM comparator for explicit regression tests only. Production code uses Angular. */
import {QuickAssistantController} from '../quick-assistant-controller.js';
import type {QuickAssistantHost,QuickAssistantOperation,QuickAssistantSnapshot} from '../quick-assistant-contract.js';

const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{
 const node=document.createElement(tag);node.className=cls;if(text!==undefined)node.textContent=text;return node;
};
const icon=(name:string)=>{
 const image=el('img','qa-glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image;
};
/** An isolated floating-window surface. Never mounted by browser or research
 * routes. Embedding owner must supply a real isolated port and load
 * quick-assistant.css; absent that port there is no usable window. */
export class QuickAssistantView {
 private readonly state:QuickAssistantController;
 private readonly root=el('section','quick-assistant');
 constructor(mount:HTMLElement,host:QuickAssistantHost,private readonly locale:'zh-CN'|'en-US'='zh-CN'){
  this.state=new QuickAssistantController(host);
  this.root.hidden=true;
  this.root.setAttribute('aria-label',this.label('助手','Assistant'));
  mount.replaceChildren(this.root);
 }
 private label(zh:string,en:string){return this.locale==='en-US'?en:zh;}
 applyHostSnapshot(raw:unknown):boolean{
  if(!this.state.apply(raw))return false;
  this.root.hidden=false;this.render();return true;
 }
 detach(){this.state.detach();this.root.replaceChildren();this.root.hidden=true;}
 private phase(s:QuickAssistantSnapshot){
  const labels={unavailable:['暂不可用','Unavailable'],opening:['连接中','Connecting'],ready:['就绪','Ready'],running:['回复中','Replying'],closing:['关闭中','Closing'],failed:['连接失败','Connection failed']} as const;
  const [zh,en]=labels[s.phase];return this.label(zh,en);
 }
 private control(name:string,title:string,operation:QuickAssistantOperation,s:QuickAssistantSnapshot){
  const b=el('button','qa-control');b.type='button';b.title=title;b.setAttribute('aria-label',title);b.append(icon(name));
  b.disabled=!this.state.can(operation);
  b.onclick=()=>{if(this.state.snapshot!==s)return;this.state.request(operation);this.render();};
  return b;
 }
 private message(role:'user'|'assistant',text:string,live=false){
  const article=el('article','qa-message qa-'+role,text);
  article.setAttribute('aria-label',role==='user'?this.label('你的消息','Your message'):live?this.label('正在回复','Live reply'):this.label('助手回复','Assistant reply'));
  // Guarded host text is always inert text, not HTML, executable content,
  // completion cards, tool result receipts or local path links.
  return article;
 }
 private render(){
  const s=this.state.snapshot;
  if(!s)return;
  const oldScroll=this.root.querySelector<HTMLElement>('.qa-history');
  const scroll=oldScroll?.scrollTop??0;
  const nearBottom=!oldScroll||oldScroll.scrollHeight-oldScroll.clientHeight-scroll<30;
  const oldInput=this.root.querySelector('textarea');
  const focused=oldInput!==null&&document.activeElement===oldInput;
  const range=focused?[oldInput.selectionStart,oldInput.selectionEnd] as const:undefined;
  const header=el('header','qa-header');
  const avatar=el('div','qa-avatar');avatar.append(icon('quick-assistant'));
  const title=el('div','qa-title',this.label('助手','Assistant'));
  const status=el('span','qa-status',this.phase(s));
  status.setAttribute('role','status');
  const fresh=this.control('compose',this.label('新对话','New conversation'),'new',s);
  header.append(avatar,title,status);
  const history=el('div','qa-history');history.setAttribute('role','log');history.setAttribute('aria-live','polite');
  for(const m of s.messages)history.append(this.message(m.role,m.text));
  if(s.activeText)history.append(this.message('assistant',s.activeText,true));
  const composer=el('div','qa-composer'),input=el('textarea','qa-input');
  input.rows=2;input.maxLength=64*1024;
  input.setAttribute('aria-label',this.label('输入消息','Enter message'));
  input.placeholder=this.label('问点什么…','Ask something…');
  input.value=this.state.draft;input.readOnly=!this.state.canEdit;
  const actions=el('div','qa-actions');
  const refs=this.control('at-sign',this.label('引用','Reference')+(s.selection?' '+s.selection.references:''),'reference',s);
  const attach=this.control('add',this.label('添加附件','Attach')+(s.selection?' '+s.selection.attachments:''),'attach',s);
  const spacer=el('span','qa-spacer');
  const context=el('span','qa-context');
  const usage=s.context?new Intl.NumberFormat(this.locale).format(s.context.used)+' / '+new Intl.NumberFormat(this.locale).format(s.context.size):'— / —';
  context.title=this.label('上下文','Context')+' '+usage;context.setAttribute('aria-label',context.title);context.setAttribute('role','img');
  if(s.context){context.className+=' qa-context-known';context.style.setProperty('--qa-usage',String(Math.min(1,s.context.used/s.context.size)*360)+'deg');}
  const op=s.canStop?'stop':'send';
  const send=this.control(op,this.label(s.canStop?'暂停':'发送',s.canStop?'Stop':'Send'),op,s);
  input.oninput=()=>{if(this.state.snapshot!==s)return;this.state.setDraft(input.value);send.disabled=!this.state.can(op);};
  input.onkeydown=e=>{if(this.state.snapshot===s&&!e.isComposing&&(e.ctrlKey||e.metaKey)&&e.key==='Enter'&&this.state.can('send')){e.preventDefault();this.state.request('send');this.render();}};
  const inputBox=el('div','qa-input-box');inputBox.append(input,send);
  actions.append(refs,attach,fresh,spacer,context);
  composer.append(inputBox,actions);
  this.root.replaceChildren(header,history,composer);
  if(focused&&!input.readOnly){input.focus({preventScroll:true});if(range)input.setSelectionRange(...range);}
  history.scrollTop=nearBottom?history.scrollHeight:scroll;
 }
}
