// Native owner controls only: explicitly select a task and its reference set,
// then verify one exact daemon reverse review. The shared WebView sees only
// a single affordance, never the owner protocol.
import * as vscode from 'vscode';
import {NativeResidentPhase as P,NativeResidentDoiProvider as D,NativeResidentClaimState as S,NativeResidentClaimGrade as G,type NativeResidentView,type ReviewNativeResidentAction,type NativeResidentReference,type NativeResidentControlResult,type NativeResidentOriginalDisplay} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type {NativeResearchAgentClient} from './native_research_agent';
import {residentActorScope,residentChoiceAllows,residentReservationState,type ResidentAction} from './native_resident_model';
const local=(zh:boolean)=>(a:string,b:string)=>zh?a:b;
function phase(p:P,zh:boolean){const t=local(zh);return ({[P.OPENING]:t('启动中','Opening'),[P.IDLE]:t('空闲','Idle'),[P.NEEDS_SOURCE_REVIEW]:t('等待来源审核','Source review needed'),[P.WORKING]:t('工作中','Working'),[P.BLOCKED]:t('受阻','Blocked'),[P.STOPPED]:t('已停止','Stopped'),[P.STOPPING]:t('停止中（等待回收）','Stopping (reaping)'),[P.STARTUP_FAILED]:t('启动失败','Startup failed'),[P.UNSPECIFIED]:t('未启动','Not started')})[p]??t('未启动','Not started')}
function state(s:S,zh:boolean){const t=local(zh);return ({[S.PENDING]:t('待处理','Pending'),[S.RUNNING]:t('核验中','Assessing'),[S.ASSESSED]:t('已有评估','Assessed'),[S.UNASSESSED]:t('未评估','Unassessed'),[S.UNSPECIFIED]:t('未评估','Unassessed')})[s]??t('未评估','Unassessed')}
function grade(g:G,zh:boolean){const t=local(zh);return ({[G.SUPPORTED]:t('支持','Supported'),[G.PARTIAL]:t('部分支持','Partial'),[G.CONTRADICTED]:t('矛盾','Contradicted'),[G.INSUFFICIENT]:t('证据不足','Insufficient evidence'),[G.UNASSESSED]:t('未评估','Unassessed'),[G.UNSPECIFIED]:t('未评估','Unassessed')})[g]??t('未评估','Unassessed')}
const provider=(p:D)=>p===D.CROSSREF?'Crossref':p===D.DATACITE?'DataCite':'';
const refLabel=(r:NativeResidentReference)=>r.title+' · v'+r.unitRevision;
export async function confirmNativeResident(review:Readonly<ReviewNativeResidentAction>,view:Readonly<NativeResidentView>,zh:boolean,alive:()=>boolean){
 if(!alive()||!review.request)return false;const t=local(zh),p=review.preview,a=review.request.action;let title='',detail='',accept=t('应用','Apply');
 if(p.case==='association'&&p.value.task&&(a.case==='launch'||a.case==='renew')){
  const x=p.value,launch=x.launch,task=x.task!;
  if(x.reservationRebind!==task.reservationRebind||x.reservationRebind!==(a.case==='renew'&&a.value.reservationRebind))return false;
  if(x.reservationRebind){
   if(a.case!=='renew'||!a.value.reservationRebind||!task.reservationRebind||!view.reservation||view.reservation.taskId!==task.taskId||view.reservation.taskRevision!==task.taskRevision||a.value.selection?.coordinatorEpoch!==view.coordinatorEpoch||a.value.selection?.referenceIds.length!==0||x.references.length||launch||x.reviewedPrompt!==undefined)return false;
   title=t('审核重新绑定协调器','Review Coordinator rebind');accept=t('重新绑定','Rebind');
   detail=[task.title+' · '+task.profileName,t('仅将已预留的专用验证任务绑定到当前协调器。','Bind only the previously reserved dedicated verifier task to the current Coordinator.'),t('不会审核或授权任何文献，不会启动验证器；之后仍需单独审核启动。','No literature is reviewed or authorized, and no verifier is started. Launch still requires separate review.')].join('\n');
  }else{title=a.case==='launch'?t('审核常驻验证器启动','Review resident verifier launch'):t('审核更新文献范围','Review renewed reference scope');
  detail=[x.task!.title+' · '+x.task!.profileName,t('文献范围：','Reference scope: ')+x.references.length,...x.references.map(refLabel),t('范围摘要：','Association digest: ')+x.associationRevision,...(launch?[t('可执行文件：','Executable: ')+launch.program,'SHA-256: '+launch.executableSha256,t('参数：','Arguments: ')+JSON.stringify(launch.argv),t('研究目录：','Research directory: ')+launch.workspace,t('工作目录：','Working directory: ')+(launch.workingDirectory??t('临时目录','Disposable directory')),t('环境变量引用（无值）：','Environment references (names only): ')+launch.environmentRefs.join(', '),t('网络：','Network: ')+launch.networkSummary,t('输入文件：','Auxiliary inputs: ')+launch.auxiliaryInputs.map(x=>x.path+' · '+x.sha256).join('\n'),t('配置：','Configuration: ')+launch.configChoices.map(c=>c.id+': '+String(c.value.value)).join('\n'),...(launch.customPrompt?[t('自定义提示词：','Custom prompt: ')+launch.customPrompt]:[]),t('超时：','Timeout: ')+launch.timeoutSeconds+' s',t('持续认证目录：','Persistent auth home: ')+(launch.persistentAuthHome?t('是','Yes'):t('否','No')),t('允许已配置的认证环境：','Allow configured authentication environment: ')+(a.case==='launch'&&a.value.allowProfileAuth?t('是','Yes'):t('否','No')),t('ACP 是受信任程序，非 OS 沙箱。','ACP is a trusted local program, not an OS sandbox.'),t('启动提示词：','Launch prompt: ')+x.reviewedPrompt]:[])].join('\n');if(a.case==='launch')accept=t('启动','Start');
  }
 }else if(p.case==='doi'&&a.case==='doiSource'){
  title=t('审核 DOI 来源授权','Review DOI source authorization');detail=[provider(p.value.provider),p.value.routeSummary,p.value.disclosure,t('本次允许的 DOI：','DOIs in this scope: ')+p.value.canonicalDois.length,...p.value.canonicalDois].join('\n');accept=t('授权本次来源','Authorize source');
 }else if(p.case==='localOnly'){
  title=t('仅使用本地题录？','Use local bibliography only?');detail=t('不查询外部 DOI；已审核 ACP 模型会话仍可执行核验。','Do not query an external DOI registry; the reviewed ACP model session may still assess claims.');
 }else if(p.case==='claim'&&a.case==='queueClaim'){
  // Called only for a future trusted exact native document selection; never
  // from a WebView-supplied quote/attachment/offset.
  title=t('审核主张核验','Review claim assessment');detail=[p.value.reference?refLabel(p.value.reference):'',t('主张：','Claim: ')+a.value.claim,t('原文选区：','Original selection: ')+a.value.selectedQuote,t('主张摘要：','Claim digest: ')+p.value.claimSha256,t('选区摘要：','Selection digest: ')+p.value.quoteSha256].join('\n');
 }else if(p.case==='cancelClaim'){
  title=t('取消待处理主张？','Cancel pending claim?');detail=[t('记录序号：','Record sequence: ')+p.value.createdSequence,t('保留原记录，不再执行。','Retain original record without executing.')].join('\n');accept=t('取消主张','Cancel claim');
 }else if(p.case==='stop'){
  title=t('停止常驻验证器？','Stop resident verifier?');detail=p.value.title+' · '+phase(p.value.phase,zh)+'\n'+t('停止并撤销本次来源范围；回收结果以实际状态为准。','Stop and revoke this source scope; reaping is confirmed by the actual live status.');accept=t('停止','Stop');
 }else return false;
 const choice=await vscode.window.showWarningMessage(title,{modal:true,detail},accept);return alive()&&choice===accept;
}
export async function showNativeResidentConfiguration(client:NativeResearchAgentClient,zh:boolean,alive:()=>boolean,openOriginal?:(display:NativeResidentOriginalDisplay)=>Promise<void>){
 const t=local(zh);if(!alive()||!client.canControlResident)return;let view=await client.residentView();if(!alive())return;const l=view.live,witness=residentActorScope(view),reserved=residentReservationState(view);
 const displayStatus=l?phase(l.phase,zh):reserved==='rebind'?t('已预留 · 待重新绑定协调器','Reserved · Coordinator rebind needed'):reserved==='ready'?t('已预留 · 待启动审核','Reserved · Launch review needed'):reserved==='blocked'?t('已预留 · 当前不可用','Reserved · Currently unavailable'):t('未启动','Not started');
 const actions:{label:string;description?:string;key:string}[]=[{label:t('状态','Status'),description:displayStatus,key:'status'}];
 if(view.schedulerAvailable){if(view.taskChoices.some(x=>residentChoiceAllows(x,'launch')))actions.push({label:t('启动','Start'),key:'launch'});if(view.taskChoices.some(x=>residentChoiceAllows(x,'renew')))actions.push({label:t('更新文献范围','Renew reference scope'),key:'renew'});if(reserved==='rebind')actions.push({label:t('重新绑定协调器','Rebind Coordinator'),key:'rebind'});
 if(witness&&l?.phase===P.NEEDS_SOURCE_REVIEW&&!l.localOnly&&l.doiProvider===D.UNSPECIFIED)actions.push({label:t('审核 DOI 来源','Review DOI source'),key:'doi'});
 if(witness&&l&&!l.localOnly&&l.doiProvider===D.UNSPECIFIED)actions.push({label:t('仅本地题录','Local bibliography only'),key:'local'});
 if(l?.attemptId&&![P.STOPPED,P.STOPPING,P.STARTUP_FAILED].includes(l.phase))actions.push({label:t('停止并撤销来源','Stop and revoke source'),key:'stop'});}
 if(openOriginal&&client.canOpenOriginalSource&&witness&&l?.references.length)actions.push({label:t('打开审核原文','Open reviewed original'),key:'original'});
 actions.push({label:t('主张核验记录','Claim assessment history'),key:'claims'});
 const selected=await vscode.window.showQuickPick(actions,{title:t('常驻验证器','Resident verifier')});if(!selected||!alive())return;let action:ResidentAction|undefined;
 if(selected.key==='status'){void vscode.window.showInformationMessage(l?.title??view.reservation?.title??t('常驻验证器','Resident verifier'),{modal:true,detail:[displayStatus,...(l?[l.localOnly?t('本地题录','Local bibliography'):provider(l.doiProvider)||t('尚未授权来源','Source not authorized'),t('已审核文献：','Reviewed references: ')+l.references.length,...l.references.map(refLabel)]:[]),...(reserved?[t('预留任务尚未启动，未授予文献范围。','The reserved task has not started; no reference scope is granted.'),...(reserved==='blocked'?[t('需等待当前协调器与已配置角色可用。','Wait until the current Coordinator and configured role are available.')]:[])]:[]),...(witness&&l?.references.length?[client.canOpenOriginalSource?t('可选择已审核 UTF-8 文本或 Markdown 原文；PDF 仍使用原生文献阅读器。','Reviewed UTF-8 text or Markdown originals are available; use the native literature reader for PDF.'):t('当前 VS Code 无精确原文选区接口；请在原生文献阅读器提交主张。','Exact original selection is not available in VS Code; submit claims in the native literature reader.')]:[])].join('\n')});return}
 if(selected.key==='rebind'){
  const choice=view.taskChoices.find(x=>residentChoiceAllows(x,'rebind'));
  if(!choice||!view.reservation||!view.coordinatorEpoch||reserved!=='rebind'||!alive())return;
  action={case:'renew',value:{reservationRebind:true,selection:{taskId:choice.taskId,expectedTaskRevision:choice.taskRevision,referenceIds:[],coordinatorEpoch:view.coordinatorEpoch}}};
 }else if(selected.key==='launch'||selected.key==='renew'){
  const launch=selected.key==='launch',operation=launch?'launch':'renew',choices=view.taskChoices.filter(x=>residentChoiceAllows(x,operation));
  const task=await vscode.window.showQuickPick(choices.map(x=>({label:x.title,description:x.profileName,task:x})),{title:t('选择验证任务','Choose verifier task')});if(!task||!alive()||!view.coordinatorEpoch)return;
  const epoch=view.coordinatorEpoch,choice=task.task,chosen=new Map<string,NativeResidentReference>();
  // Page only on explicit gesture. No auto-load all references or implicit
  // grant to newly added references. Each selection is sealed by reverse review.
  for(let page=0;page<64&&alive();page++){
   if(view.coordinatorEpoch!==epoch||!view.taskChoices.some(x=>x.taskId===choice.taskId&&x.taskRevision===choice.taskRevision&&residentChoiceAllows(x,operation)))throw Error('Resident selection changed');
   const items=view.eligibleReferences.map(r=>({label:r.title,description:'v'+r.unitRevision,reference:r,picked:!launch&&!!l?.references.some(x=>x.referenceId===r.referenceId&&x.unitRevision===r.unitRevision)}));
   const refs=await vscode.window.showQuickPick(items,{canPickMany:true,title:t('选择可核验文献','Select reference scope'),placeHolder:t('未选择的文献不授权','Unselected references are not authorized')});if(!refs||!alive())return;for(const r of refs)chosen.set(r.reference.referenceId,r.reference);
   if(chosen.size>256)throw Error('Reference selection exceeds 256');
   if(!view.nextReferenceOffset)break;
   const next=await vscode.window.showQuickPick([{label:t('审核已选文献','Review selected references')+' ('+chosen.size+')',more:false},{label:t('下一页','Next page'),more:true}],{title:t('文献范围','Reference scope')});if(!next||!alive())return;if(!next.more)break;view=await client.residentView(0n,32,view.nextReferenceOffset);
  }
  const selection={taskId:choice.taskId,expectedTaskRevision:choice.taskRevision,referenceIds:[...chosen.keys()],coordinatorEpoch:epoch};
  // Profile auth is separate explicit opt-in and cannot be passed by WebView.
  if(launch){const auth=await vscode.window.showQuickPick([{label:t('不使用已配置认证环境','Without configured authentication'),allow:false},{label:t('允许已配置认证环境','Allow configured authentication environment'),allow:true}],{title:t('启动环境','Launch environment')});if(!auth||!alive())return;action={case:'launch',value:{selection,allowProfileAuth:auth.allow}};}else action={case:'renew',value:{selection}};
 }else if(selected.key==='doi'&&witness){
  const p=await vscode.window.showQuickPick([{label:'Crossref',value:D.CROSSREF},{label:'DataCite',value:D.DATACITE}],{title:t('选择 DOI 权威来源','Choose DOI metadata source')});if(!p||!alive())return;action={case:'doiSource',value:{scope:witness,provider:p.value}};
 }else if(selected.key==='local'&&witness)action={case:'localOnly',value:witness};
 else if(selected.key==='stop'&&l)action={case:'stop',value:{taskId:l.taskId,expectedTaskRevision:l.taskRevision,attemptId:l.attemptId,actor:l.actor}};
 else if(selected.key==='original'&&openOriginal&&witness&&l&&client.canOpenOriginalSource){
  const ref=await vscode.window.showQuickPick(l.references.map(r=>({label:r.title,description:'v'+r.unitRevision,reference:r})),{title:t('选择已审核文献','Select reviewed reference')});if(!ref||!alive())return;
  let offset=0;for(let page=0;page<256&&alive();page++){
   const list=await client.residentOriginalList(view,ref.reference.referenceId,offset);if(!list.choices.length){void vscode.window.showInformationMessage(t('此文献没有可用的 UTF-8 原文附件。','No eligible UTF-8 original attachment.'));return}
   const options=[...list.choices.map(c=>({label:c.displayName,description:'v'+c.attachmentVersion,source:c})),...(list.nextOffset!==undefined?[{label:t('下一页','Next page'),description:undefined,source:undefined}]:[])];
   const chosen=await vscode.window.showQuickPick(options,{title:t('选择原始文本或 Markdown','Choose original text or Markdown')});if(!chosen||!alive())return;
   if(!chosen.source){if(list.nextOffset===undefined)return;offset=list.nextOffset;continue}
   const display=await client.residentOriginalOpen(list,chosen.source.selectionId);if(alive())await openOriginal(display);return;
  }return;
 }
 else if(selected.key==='claims'){
  for(let page=0;page<32&&alive();page++){
   const rows=view.claims.map(c=>({label:state(c.state,zh)+' · '+(view.live?.references.find(r=>r.referenceId===c.referenceId)?.title??view.eligibleReferences.find(r=>r.referenceId===c.referenceId)?.title??t('历史文献','Historical reference')),description:c.state===S.ASSESSED?grade(c.grade,zh):undefined,claim:c}));
   if(!rows.length){void vscode.window.showInformationMessage(client.canOpenOriginalSource?t('暂无主张核验记录。','No claim records.'):t('暂无主张核验记录。VS Code 暂不支持提交精确原文选区。','No claim records. Exact original selection submission is unavailable in VS Code.'));return}
   const row=await vscode.window.showQuickPick([...rows,...(view.nextClaimAfter?[{label:t('下一页','Next page'),claim:undefined}]:[])],{title:t('主张核验记录','Claim assessment history')});if(!row||!alive())return;
   if(!row.claim){view=await client.residentView(view.nextClaimAfter);continue}
   const c=row.claim,scope=residentActorScope(view),canCancel=view.schedulerAvailable&&scope?.actor&&c.state===S.PENDING&&c.approvalActor?.sessionEpoch===scope.actor.sessionEpoch&&c.approvalActor?.attemptId===scope.actor.attemptId&&c.approvalActor?.taskId===scope.actor.taskId;
   if(canCancel){const cancel=await vscode.window.showQuickPick([{label:t('检查取消','Review cancellation'),cancel:true},{label:t('关闭','Close'),cancel:false}],{title:row.label});if(!cancel?.cancel||!alive())return;action={case:'cancelClaim',value:{scope,claimId:c.claimId,expectedUpdatedSequence:c.updatedSequence}};}else void vscode.window.showInformationMessage(row.label,{modal:true,detail:grade(c.grade,zh)});break;
  }
 }
 if(!action||!alive())return;const result=await client.residentControl(view,action);if(alive())showResult(result,zh,selected.key==='rebind');
}
function showResult(result:NativeResidentControlResult,zh:boolean,rebind=false){const t=local(zh);if(rebind&&result.outcome.case==='renewed'){void vscode.window.showInformationMessage(t('协调器已重新绑定，仍待单独启动审核。','Coordinator rebound; separate launch review is still required.'));return;}const messages={launched:t('启动已受理，请查看实际状态。','Launch admitted; inspect actual status.'),renewed:t('文献范围已更新。','Reference scope updated.'),doiAttached:t('DOI 来源已授权。','DOI source authorized.'),localOnly:t('已采用本地题录范围。','Local bibliography scope selected.'),claimQueued:t('主张已排队。','Claim queued.'),claimCancelled:t('主张已取消。','Claim cancelled.'),stopAccepted:t('停止已受理，等待实际回收。','Stop admitted; await actual reaping.')};if(result.outcome.case)void vscode.window.showInformationMessage(messages[result.outcome.case]);}
