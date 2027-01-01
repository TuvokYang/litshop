import {decodeQuickHistoryState,type QuickHistoryState,type QuickHistoryOutcome} from './quick-assistant-history-contract.js';
declare function acquireVsCodeApi():{postMessage(value:unknown):void};
const host=acquireVsCodeApi();const mount=document.getElementById('workspace');let current:QuickHistoryState|undefined;
const zh=document.documentElement.lang==='zh-CN';const label=(a:string,b:string)=>zh?a:b;
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const node=document.createElement(tag);node.className=cls;if(text!==undefined)node.textContent=text;return node;};
const status=(o:QuickHistoryOutcome)=>({completed:label('完成','Completed'),cancelled:label('已取消','Cancelled'),interrupted:label('已中断','Interrupted'),failed:label('失败','Failed'),closed:label('已关闭','Closed')})[o];
function button(title:string,s:QuickHistoryState,operation:'open'|'more'|'back',key?:string){
 const b=el('button','history-action',title);b.type='button';b.onclick=()=>{if(current!==s)return;mount?.querySelectorAll('button').forEach(x=>x.disabled=true);host.postMessage({version:1,type:'quickAssistant.archiveIntent',revision:s.revision,operation,...(key?{key}:{})});};return b;
}
function render(s:QuickHistoryState){
 if(!mount)return;
 const result=el('section','quick-history'),header=el('header','history-header');header.append(el('h2','',label('助手历史','Assistant history')));result.append(header);
 if(s.phase==='unavailable'){result.append(el('p','history-subtle',label('历史暂不可用。','History unavailable.')));mount.replaceChildren(result);return;}
 if(s.phase==='list'){
  if(!s.rows.length)result.append(el('p','history-subtle',label('暂无已归档对话。','No archived conversations.')));
  for(const row of s.rows){const b=button('',s,'open',row.key);b.className='history-row';b.append(el('span','history-name',row.title||label('未命名对话','Untitled conversation')),el('span','history-subtle',`${status(row.outcome)} · ${row.messageCount} ${label('条消息','messages')}`));result.append(b);}
 }else{
  header.prepend(button(label('返回','Back'),s,'back'));
  result.append(el('h3','history-title',s.title||label('未命名对话','Untitled conversation')),el('div','history-subtle',status(s.outcome!)));
  const messages=el('div','history-messages');if(!s.messages?.length)messages.append(el('p','history-subtle',label('没有保存的消息。','No saved messages.')));
  for(const m of s.messages??[]){const a=el('article','history-message');a.append(el('div','history-subtle',m.role==='user'?label('你','You'):label('助手','Assistant')),el('p','history-text',m.text));if(m.continues)a.append(el('span','history-subtle',label('未完','Continued')));messages.append(a);}
  result.append(messages);
  const artifacts=el('section','history-artifacts');artifacts.append(el('h3','',label('已归档成果','Archived artifacts')));
  for(const a of s.artifacts??[]){const row=el('div','history-artifact');row.append(el('span','history-name',a.name),el('span','history-subtle',new Intl.NumberFormat(document.documentElement.lang,{style:'unit',unit:'byte',notation:'compact'}).format(a.bytes)));artifacts.append(row);}
  if(!s.artifacts?.length)artifacts.append(el('p','history-subtle',label('暂无已归档文件。','No archived files.')));
  result.append(artifacts);
 }
 if(s.more)result.append(button(label('下一页','Next page'),s,'more'));
 mount.replaceChildren(result);mount.scrollTop=0;
}
window.addEventListener('message',event=>{const next=decodeQuickHistoryState(event.data);if(!next||current&&next.revision<=current.revision)return;current=next;render(next);});
host.postMessage({version:1,type:'quickAssistant.archiveReady'});
