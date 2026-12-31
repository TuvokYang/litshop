// Read-only records from the currently held scheduler view. A saved scope is
// not evidence of live owner authorization. Never expose handles or rule text.
import type {GraphControlSummary,ProgressTaskRow,Role} from './contracts.js';
import {taskDisplayTitle} from './contracts.js';
const roles:Record<Role,string>={coordinator:'协调器',executor:'执行器',verifier:'验证器',reviewer:'审查器',writer:'写作',researcher:'研究器'};
export function graphRevisionLabel(pin:{projectGeneration:string;graphRevision:string}|undefined,actual:string|undefined,generation:string){
 const out:string[]=[];if(pin)out.push((pin.projectGeneration===generation?'固定':'旧代固定')+' v'+pin.graphRevision);if(actual)out.push('实际 v'+actual);return out.join(' / ');
}
export function createGraphRecordsDialog(doc:Document,scope:GraphControlSummary,tasks:readonly ProgressTaskRow[],generation:string,partial:boolean){
 const node=<K extends keyof HTMLElementTagNameMap>(tag:K,css='',text='')=>{const e=doc.createElement(tag);e.className=css;e.textContent=text;return e;};
 const dialog=node('dialog','graph-records-dialog'),header=node('header','graph-records-header'),title=node('span','','研究图记录'),close=node('button','graph-records-close','×');close.type='button';close.setAttribute('aria-label','关闭');
 header.append(title,close);dialog.append(header);close.addEventListener('click',()=>dialog.close());
 const tabs=node('div','graph-records-tabs'),content=node('div','graph-records-content');dialog.append(tabs,content);
 const definitions=[['scope','范围'],['proposals','待审提案'],['pins','固定版本']] as const;
 type Tab=typeof definitions[number][0];let current:Tab=scope.pendingProposals.length?'proposals':'scope';
 const pair=(name:string,value:string)=>{const row=node('div','graph-records-row');row.append(node('span','',name),node('span','graph-records-value',value));return row;};
 const render=()=>{tabs.replaceChildren();content.replaceChildren();for(const [id,name]of definitions){const b=node('button','graph-records-tab',name);b.type='button';b.classList.toggle('selected',current===id);b.setAttribute('aria-pressed',String(current===id));b.addEventListener('click',()=>{current=id;render()});tabs.append(b);}
 if(current==='scope'){const state=scope.savedGrant?(scope.savedGeneration===generation?'已保存 · 实时授权仅宿主可确认':'旧代记录'):(scope.savedRevision?'已撤销':'无记录');content.append(pair('授权记录',state));if(scope.savedGrant){const selected=[scope.topology?'拓扑':undefined,scope.taskRules?'任务规则':undefined,scope.roleTemplate?'角色提示':undefined].filter(Boolean).join('、');content.append(pair('范围',selected),pair('角色',scope.childRoles.map(r=>roles[r]).join('、')),pair('固定任务上限',String(scope.maxPins)));}}
 else if(current==='proposals'){for(const p of scope.pendingProposals){const row=node('div','graph-records-proposal');row.append(pair('来源轮次',p.sourceTurn),pair('基础版本','v'+p.baseRevision),pair('变更 / 固定任务',p.editCount+' / '+p.pinCount));content.append(row)}if(!scope.pendingProposals.length)content.append(node('span','muted','无待审提案'));else content.append(node('div','muted','详细变更及审核请在宿主中查看。'))}
 else{for(const task of tasks){const label=graphRevisionLabel(task.graphPin,task.actualAgent?.graphRevision,generation);if(label)content.append(pair(taskDisplayTitle(task.title,task.committedSummary),label))}if(!content.childElementCount)content.append(node('span','muted','无固定版本记录'));if(partial)content.append(node('span','muted','当前仅展示已加载任务'));}
 };render();return dialog;
}
