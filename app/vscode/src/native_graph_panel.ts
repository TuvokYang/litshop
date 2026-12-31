// Trusted native VS Code selectors and one reverse approval per mutation.
// The shared WebView sees only a graph affordance, not the owner protocol.
import * as vscode from 'vscode';
import {ResearchRole as Role,NativeGraphProposalState as State,type NativeGraphView,type ReviewNativeGraphAction,type NativeGraphControlResult,type NativeGraphRoleChoice,type NativeGraphProposal} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeResearchAgentClient} from './native_research_agent';
import type {GraphAction} from './native_graph_model';
const role=(r:Role,zh:boolean)=>({1:zh?'协调器':'Coordinator',2:zh?'执行器':'Executor',3:zh?'验证器':'Verifier',4:zh?'写作':'Writer',5:zh?'审查器':'Reviewer',7:zh?'研究器':'Researcher'} as Record<number,string>)[r]??(zh?'未解析角色':'Unresolved role');
const label=(r:NativeGraphRoleChoice,zh:boolean)=>r.name??role(r.role,zh);
type Localize=(a:string,b:string)=>string;
const name=(view:Readonly<NativeGraphView>,id:string,zh:boolean)=>view.taskLabels.find(x=>x.taskId===id)?.title??view.graph?.tasks.find(x=>x.taskId===id)?.title??(zh?'未解析的历史任务':'Unresolved historical task');
function proposalText(view:Readonly<NativeGraphView>,p:NativeGraphProposal,zh:boolean){
 const t:Localize=(a,b)=>zh?a:b,types=['',t('加入任务','Include task'),t('移除任务','Remove task'),t('声明输入','Declare input'),t('声明输出','Declare output'),t('移除输入','Remove input'),t('移除输出','Remove output'),t('连接','Link'),t('断开','Unlink'),t('任务规则','Task rules'),t('角色提示','Role prompt')];
 const rows=p.edits.map(e=>[types[e.kind],name(view,e.taskId,zh),e.portId,e.signalKind?String(e.signalKind):undefined,e.targetTaskId?'→ '+name(view,e.targetTaskId,zh):undefined,e.inputSlot,e.kind===9?(e.taskRules.length?e.taskRules.join('\n'):t('清除协调器规则','Clear Coordinator rules')):undefined,e.kind===10?(e.rolePromptOverride??t('清除覆盖','Clear override')):undefined].filter(Boolean).join(' · '));
 return [t('来源轮次 ','Source turn ')+p.sourceTurn,t('基础版本 ','Base revision ')+p.baseRevision,'SHA-256: '+p.draftDigest,...rows,...p.pins.map(x=>t('固定任务：','Pin task: ')+name(view,x.taskId,zh)+' · v'+x.expectedTaskRevision)].join('\n');
}
export async function confirmNativeGraph(review:Readonly<ReviewNativeGraphAction>,view:Readonly<NativeGraphView>,zh:boolean,live:()=>boolean){
 if(!live()||!review.request)return false;const t:Localize=(a,b)=>zh?a:b;const a=review.request.action,p=review.preview;let detail:string,title:string,accept=t('应用','Apply');
 if(p.case==='scopePolicy'){const x=p.value;title=a.case==='revokeScope'?t('撤销协调器图控制范围？','Revoke Coordinator graph scope?'):t('审核协调器图控制范围','Review Coordinator graph scope');
 if(!x.coordinator)return false;detail=[label(x.coordinator,zh)+' · '+role(x.coordinator.role,zh),...x.children.map(c=>label(c,zh)+' · '+role(c.role,zh)),[x.topology?t('拓扑','Topology'):'',x.taskRules?t('任务规则','Task rules'):'',x.roleTemplate?t('角色提示','Role prompt'):''].filter(Boolean).join(' / '),t('固定任务上限：','Maximum pins: ')+x.maxPins,t('仅本次宿主打开研究时的授权生效；不会自动替换任务已固定的图。','Owner grant applies to this open study; existing pinned graphs do not change automatically.')].join('\n');if(a.case==='revokeScope')accept=t('撤销','Revoke');}
 else if(p.case==='proposal'&&p.value.proposal&&a.case==='proposalDecision'){title=a.value.apply?t('审核研究图提案','Review graph proposal'):t('拒绝研究图提案？','Reject graph proposal?');detail=proposalText(view,p.value.proposal,zh);if(!a.value.apply)accept=t('拒绝','Reject');}
 else if(p.case==='pins'){title=t('审核固定任务图版本','Review task graph pins');detail=p.value.items.map(x=>x.title+' · '+role(x.role,zh)+' · '+t('任务版本 ','Task revision ')+x.expectedTaskRevision+' → '+t('图版本 ','Graph revision ')+x.graphRevision+'\nSHA-256: '+x.graphDigest+'\n'+t('任务配置摘要：','Task configuration digest: ')+x.taskConfigDigest).join('\n\n');}else return false;
 const pick=await vscode.window.showWarningMessage(title,{modal:true,detail},accept);return live()&&pick===accept;
}
export async function showNativeGraphConfiguration(client:NativeResearchAgentClient,zh:boolean,live:()=>boolean){
 const t:Localize=(a,b)=>zh?a:b;if(!live()||!client.canControlGraph)return;
 let view=await client.graphView();if(!live())return;
 const state=view.scopeState,scopeState=state?.active?t('实时启用','Active'):state?.policy?t('已保存，当前未启用','Saved, not active'):state?t('已撤销','Revoked'):t('未配置','Not configured');
 const options=[{label:t('范围','Scope'),description:scopeState,key:'scope'},{label:t('待审提案','Proposals'),description:String(view.proposals.filter(p=>p.state===State.PENDING).length)+(view.nextProposalAfter?' +':''),key:'proposals'},{label:t('固定版本','Pinned versions'),description:view.latestRevision?'v'+view.latestRevision:t('无图版本','No registered graph'),key:'pins'}];
 const tab=await vscode.window.showQuickPick(options,{title:t('研究图','Research graph')});if(!live()||!tab)return;
 let action:GraphAction|undefined;
 if(tab.key==='scope'){
  if(!view.schedulerAvailable){const p=state?.policy;void vscode.window.showInformationMessage(t('范围记录（只读）','Scope record (read only)'),{modal:true,detail:[scopeState,...(p?.coordinator?[label(p.coordinator,zh),...p.children.map(c=>label(c,zh)),[p.topology?t('拓扑','Topology'):'',p.taskRules?t('任务规则','Task rules'):'',p.roleTemplate?t('角色提示','Role prompt'):''].filter(Boolean).join(' / '),t('固定任务上限 ','Maximum pins ')+p.maxPins]:[])].join('\n')});return}
  const select=await vscode.window.showQuickPick([{label:t('配置范围','Configure scope'),key:'set'},...(state?.policy?[{label:t('撤销范围','Revoke scope'),key:'revoke'}]:[])],{title:t('范围','Scope')+' · '+scopeState});if(!select||!live())return;
  if(select.key==='revoke'&&state)action={case:'revokeScope',value:{expectedScopeRevision:state.revision}};
  else if(select.key==='set'){
   const coordinator=await vscode.window.showQuickPick(view.roleChoices.filter(c=>c.role===Role.COORDINATOR).map(c=>({label:label(c,zh),description:role(c.role,zh),choice:c})),{title:t('选择协调器','Coordinator')});if(!coordinator||!live())return;
   const children=await vscode.window.showQuickPick(view.roleChoices.filter(c=>c.role!==Role.COORDINATOR).map(c=>({label:label(c,zh),description:role(c.role,zh),choice:c,picked:state?.policy?.children.some(x=>x.selectionId===c.selectionId)??false})),{canPickMany:true,title:t('选择可配置任务角色','Task role scope')});if(!children?.length||children.length>32||!live())return;
   const changes=await vscode.window.showQuickPick([{label:t('拓扑','Topology'),key:'topology',picked:state?.policy?.topology??false},{label:t('任务规则','Task rules'),key:'taskRules',picked:state?.policy?.taskRules??false},{label:t('角色提示','Role prompt'),key:'roleTemplate',picked:state?.policy?.roleTemplate??false}],{canPickMany:true,title:t('可变更项','Allowed graph changes')});if(!changes?.length||!live())return;
   const max=await vscode.window.showInputBox({title:t('固定任务上限','Maximum pinned tasks'),value:String(state?.policy?.maxPins??1),validateInput:v=>/^(?:[1-9]|[12][0-9]|3[0-2])$/.test(v)?undefined:t('输入 1–32','Enter 1–32')});if(!max||!live())return;
   action={case:'setScope',value:{expectedScopeRevision:state?.revision,coordinatorSelectionId:coordinator.choice.selectionId!,childSelectionIds:children.map(x=>x.choice.selectionId!),topology:changes.some(x=>x.key==='topology'),taskRules:changes.some(x=>x.key==='taskRules'),roleTemplate:changes.some(x=>x.key==='roleTemplate'),maxPins:Number(max)}};
  }
 }else if(tab.key==='proposals'){
  for(let page=0;page<128&&live();page++){
   const rows=view.proposals.map(p=>({label:t('来源轮次 ','Turn ')+p.sourceTurn+' · v'+p.baseRevision,description:p.state===State.PENDING?t('待审','Pending'):p.state===State.REJECTED?t('已拒绝','Rejected'):p.state===State.APPLIED?t('已应用','Applied'):t('图已提交；待固定 v','Graph committed; pins pending v')+p.appliedGraphRevision,proposal:p}));
   const choice=await vscode.window.showQuickPick([...rows,...(view.nextProposalAfter?[{label:t('下一页','Next page'),proposal:undefined}]:[])],{title:t('提案','Proposals')});if(!choice||!live())return;
   if(!choice.proposal){view=await client.graphView(view.nextProposalAfter);continue}const p=choice.proposal;
   if(p.state!==State.PENDING||!view.schedulerAvailable){void vscode.window.showInformationMessage(choice.label,{modal:true,detail:proposalText(view,p,zh)});return}
   const available=p.projectGeneration===view.scope?.projectGeneration&&p.edits.every(e=>view.taskLabels.some(l=>l.taskId===e.taskId&&l.title)&&(!e.targetTaskId||view.taskLabels.some(l=>l.taskId===e.targetTaskId&&l.title)))&&p.pins.every(x=>view.taskLabels.some(l=>l.taskId===x.taskId&&l.title));
   const decision=await vscode.window.showQuickPick([...(available?[{label:t('审核并应用','Review and apply'),apply:true}]:[]),{label:t('审核并拒绝','Review and reject'),apply:false}],{title:choice.label});if(!decision||!live())return;action={case:'proposalDecision',value:{proposalId:p.proposalId,expectedProposalRevision:p.revision,apply:decision.apply}};break;
  }
 }else{
  if(view.latestRevision===0n){void vscode.window.showInformationMessage(t('尚无可固定图版本。','No registered graph version.'));return}
  const revision=await vscode.window.showInputBox({title:t('明确选择图版本','Select exact graph revision'),prompt:t('当前最新仅供参考：v','Latest for reference only: v')+view.latestRevision,validateInput:v=>/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=view.latestRevision?undefined:t('输入存在的版本号','Enter an existing revision')});if(!revision||!live())return;
  view=await client.graphView(0n,0,BigInt(revision));if(!live()||!view.graph)return;const g=view.graph;if(g.requiresRoleRebind||g.projectGeneration!==view.scope?.projectGeneration||!view.schedulerAvailable){const items=g.tasks.map(x=>x.title+' · '+role(x.role,zh)+': '+x.inputs.map(p=>p.id).join(', ')+' → '+x.outputs.map(p=>p.id).join(', '));const links=g.links.map(x=>name(view,x.sourceTaskId,zh)+' / '+x.outputPort+' → '+name(view,x.targetTaskId,zh)+' / '+x.inputSlot);void vscode.window.showInformationMessage(!view.schedulerAvailable?t('图记录（只读）','Graph record (read only)'):t('此图需要重新绑定角色，禁止固定。','This graph requires role rebinding and cannot be pinned.'),{modal:true,detail:['v'+g.revision,...items,...links].join('\n')});return}
  const tasks=await vscode.window.showQuickPick(g.tasks.filter(x=>x.pending&&x.taskRevision>0n&&view.taskLabels.some(l=>l.taskId===x.taskId&&l.title===x.title&&l.taskRevision===x.taskRevision&&l.role===x.role)).map(x=>({label:x.title,description:role(x.role,zh)+(x.savedGraphRevision?' · v'+x.savedGraphRevision:''),task:x})),{canPickMany:true,title:t('固定到待执行任务 · v','Pin pending tasks · v')+g.revision});if(!tasks?.length||tasks.length>32||!live())return;
  action={case:'pinTasks',value:{graphRevision:g.revision,items:tasks.map(x=>({taskId:x.task.taskId,expectedTaskRevision:x.task.taskRevision}))}};
 }
 if(!action||!live())return;const result=await client.graphControl(view,action);if(!live())return;showResult(result,zh);
}
function showResult(result:NativeGraphControlResult,zh:boolean){const t:Localize=(a,b)=>zh?a:b,o=result.outcome;if(o.case==='scopeState'){void vscode.window.showInformationMessage(o.value.policy?(o.value.active?t('范围已启用','Scope activated'):t('范围已保存；当前启用状态未核验','Scope saved; active status unverified')):t('范围已撤销','Scope revoked'));}else if(o.case==='proposal'){if(o.value.state===State.COMMITTED_AWAITING_PINS)void vscode.window.showWarningMessage(t('图已提交，固定任务未全部确认。请检查版本，勿重复应用。v','Graph committed; pin outcome incomplete. Inspect the revision; do not replay. v')+o.value.graphRevision);else void vscode.window.showInformationMessage(o.value.state===State.REJECTED?t('提案已拒绝','Proposal rejected'):t('图已应用 v','Graph applied v')+o.value.graphRevision);}else if(o.case==='pins')void vscode.window.showInformationMessage(t('固定版本记录已更新','Graph pin records updated'));}
