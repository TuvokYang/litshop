// Packaged native owner panel only. Browser preview never imports this entry
// or obtains a transport. Reuses the approved research card/composer classes.
import {ResearchView,renderApiCard,renderConversationBody} from './research-view.js';
import {decodeNativeResearchView,type NativeResearchIntent,type NativeResearchOperation,type NativeResearchView,nativeResearchFailureLabel} from './native-research-contract.js';
declare function acquireVsCodeApi():{postMessage(message:NativeResearchIntent):void};
const api=acquireVsCodeApi(),workspace=document.getElementById('workspace')!;
// This instance renders only shared chrome. Its ordinary ResearchHost has no
// command transport: native owner actions retain the native intent envelope.
const chrome=new ResearchView(workspace,{send:()=>{throw Error('No ordinary research command route in owner panel')}});
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const icon=(name:string)=>{const n=el('img','glyph');n.src=new URL('icons/'+name+'.svg',import.meta.url).href;n.alt='';n.setAttribute('aria-hidden','true');return n};
let snapshot:NativeResearchView|undefined,draft='';
const theme=()=>{document.documentElement.dataset.theme=document.body.classList.contains('vscode-dark')||document.body.classList.contains('vscode-high-contrast')?'dark':'light'};theme();new MutationObserver(theme).observe(document.body,{attributes:true,attributeFilter:['class']});
const t=(zh:string,en:string)=>snapshot?.locale==='en-US'?en:zh;
function send(op:NativeResearchOperation,text?:string,expected=snapshot){if(!snapshot||snapshot!==expected||snapshot.busy)return;api.postMessage({version:1,type:'nativeResearch.intent',revision:snapshot.revision,operation:op,...(op==='send'?{text}:{})})}
const action=(text:string,operation:NativeResearchOperation,enabled:boolean,glyph?:string)=>{const expected=snapshot,b=el('button',glyph?'iconbtn':'ghost',glyph?undefined:text);b.type='button';b.title=text;b.setAttribute('aria-label',text);if(glyph)b.append(icon(glyph));b.disabled=!enabled;b.onclick=()=>send(operation,undefined,expected);return b};
function render(){
 const s=snapshot;if(!s)return;
 const oldScroll=workspace.querySelector('.conversation'),scroll=oldScroll?.scrollTop??0,bottom=!oldScroll||oldScroll.scrollHeight-oldScroll.clientHeight-scroll<48;
 const oldInput=workspace.querySelector('textarea'),focused=oldInput!==null&&document.activeElement===oldInput,selection=focused?[oldInput.selectionStart,oldInput.selectionEnd] as const:undefined;
 const view=el('div','mock-chat research-view native-research'),extra:HTMLElement[]=[];
 if(s.kind==='coordinator'&&s.canControlGraph)extra.push(action(t('研究图','Research graph'),'graph',!s.busy,'chain'));
 if(s.kind==='coordinator'&&s.canControlResident)extra.push(action(t('常驻验证器','Resident verifier'),'resident',!s.busy,'agent-verifier'));
 if(s.kind==='manual')extra.push(action(t('请求收回任务','Request task reclaim'),'reclaim',!s.busy&&s.state.canReclaim));
 const header=chrome.renderNativeOwnerHeader(s,{refresh:()=>send('refresh',undefined,s),canRefresh:!s.busy&&!s.replacementOutcome,additional:extra,isCurrent:()=>snapshot===s},render);view.append(header.head);
 const pane=el('div','conversation-pane'),conversation=el('div','conversation');conversation.setAttribute('role','log');
 if(s.kind==='manual')conversation.append(el('div','history-availability',t('历史任务后续对话（不修改原任务记录）','Follow-up to a historical task (original record unchanged)')));
 if(s.historyIssue)conversation.append(el('div','history-availability',s.historyIssue==='missing'?t('记录缺失','History missing'):s.historyIssue==='limited'?t('仅显示已完整读取的记录','Only fully loaded records shown'):t('历史记录暂不可用','History unavailable')));
 for(const m of s.messages){
  if(m.human){const card=el('article','message human');card.dataset.kind='user';const body=el('div','message-body');renderConversationBody(body,m.text);card.append(body);conversation.append(card)}
  else{const {card}=renderApiCard('assistant',m.text);if(!m.complete)card.append(el('small','projection-more',t('此消息尚未加载完整','Message continues in next page')));conversation.append(card)}
 }
 if(s.state.activeText){const {card}=renderApiCard('assistant',s.state.activeText);card.dataset.nativePreview='true';if(s.state.previewTruncated)card.append(el('small','projection-more',t('正在回复，预览部分内容','Live response, partial preview')));conversation.append(card)}
 if(s.state.previewTruncated&&!s.state.activeText)conversation.append(el('small','projection-more',t('回复预览不完整','Live preview incomplete')));
 if(s.hasMore)conversation.append(action(t('加载后续记录','Load more history'),'more',!s.busy));
 if(!s.messages.length&&!s.state.activeText&&!s.historyIssue)conversation.append(el('div','history-availability',s.state.canStart?t('连接 Agent 后开始对话','Connect an Agent to start'):t('还没有对话记录','No recorded conversation yet')));
 pane.append(conversation);if(header.progress)pane.append(header.progress);view.append(pane);
 const phase=s.state.connectionFailure?nativeResearchFailureLabel(s.state.connectionFailure,s.locale):s.state.archiveFailed?t('记录失败，请勿重发','History write failed; do not resend'):({disconnected:t('未连接','Disconnected'),opening:t('连接中','Connecting'),ready:t('就绪','Ready'),running:t('运行中','Running'),closing:t('关闭中','Closing'),closed:t('已关闭','Closed'),failed:t('失败','Failed')})[s.state.phase];
 const statusHint=s.replacementOutcome?(s.replacementOutcome==='applied'?t('旧任务已归档；后继任务待执行（未启动）','Old task archived; successor pending (not launched)'):t('续接结果未确认，请检查记录，勿重复操作','Replacement outcome unconfirmed; inspect records, do not replay')):s.state.reclaim?({requested:t('待协调器决定','Awaiting Coordinator'),approved:t('已批准，待重新分派','Approved; awaiting reassignment'),rejected:t('已拒绝','Rejected'),consumed:t('已恢复待分派','Returned to pending')})[s.state.reclaim]:s.canReplaceTask?t('/newtask · Ctrl+Enter','/newtask · Ctrl+Enter'):s.state.canSend?t('Ctrl+Enter 发送','Ctrl+Enter Send'):phase;
 const shell=chrome.renderNativeOwnerComposer({view:s,draft,isCurrent:()=>snapshot===s,onDraft:value=>{if(snapshot===s)draft=value},onIntent:(operation,text)=>send(operation,text,s),rerender:render,statusHint});
 const input=shell.querySelector('textarea')!;view.append(shell);workspace.replaceChildren(view);
 if(focused&&!input.readOnly){input.focus({preventScroll:true});if(selection)input.setSelectionRange(...selection)}
 requestAnimationFrame(()=>{conversation.scrollTop=bottom?conversation.scrollHeight:scroll});
}
window.addEventListener('message',event=>{const next=decodeNativeResearchView(event.data);if(!next||snapshot&&next.revision<snapshot.revision)return;if(snapshot&&next.kind!==snapshot.kind){draft='';chrome.resetNativeOwnerChrome()}if(next.clearDraft!==undefined&&next.clearDraft===draft)draft='';snapshot=next;render()});
api.postMessage({version:1,type:'nativeResearch.ready'});
