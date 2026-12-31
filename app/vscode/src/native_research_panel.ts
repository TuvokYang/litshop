import * as vscode from 'vscode';
import {randomBytes} from 'node:crypto';
import {create} from '@bufbuild/protobuf';
import {canonicalNativeResearchLaunch,NativeResearchAgentClient,type NativeResearchSelection,type MainHistoryRead} from './native_research_agent';
import {confirmNativeResident,showNativeResidentConfiguration} from './native_resident_panel';
import {confirmNativeGraph,showNativeGraphConfiguration} from './native_graph_panel';
import {NativeResearchBridge} from './native_research_bridge';
import {RpcProblem,type ApplicationClient,type Scope} from './rpc';
import {NativeResearchWorkflowSchema,ResearchRole,ResearchTaskStatus,type NativeResearchProfileChoice,type ResearchSummary,type ResearchProgressCursor,type NativeResearchStatus,type ReviewNativeResearchAction} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {readCoordinatorSnapshot} from './coordinator_progress_model';
import {readCoordinatorHistorySnapshot} from './coordinator_history_model';
import type {Role} from '../../../ui/webview/src/contracts';
const escape=(s:string)=>s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
const role=(r?:ResearchRole):Exclude<Role,'coordinator'>|undefined=>({[ResearchRole.EXECUTOR]:'executor',[ResearchRole.VERIFIER]:'verifier',[ResearchRole.REVIEWER]:'reviewer',[ResearchRole.WRITER]:'writer',[ResearchRole.RESEARCHER]:'researcher'} as const)[r as 2|3|4|5|7];
const roleName=(r:ResearchRole,zh:boolean)=>({[ResearchRole.COORDINATOR]:zh?'协调器':'Coordinator',[ResearchRole.EXECUTOR]:zh?'执行器':'Executor',[ResearchRole.VERIFIER]:zh?'验证器':'Verifier',[ResearchRole.REVIEWER]:zh?'审查器':'Reviewer',[ResearchRole.WRITER]:zh?'写作':'Writer',[ResearchRole.RESEARCHER]:zh?'研究器':'Researcher'} as Record<number,string>)[r];
const selectionStatus=[ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED];
type Current={project:ResearchSummary;read:ApplicationClient;client:NativeResearchAgentClient;panel:vscode.WebviewPanel;bridge?:NativeResearchBridge<NativeResearchProfileChoice>;subs:vscode.Disposable[];messageSub?:vscode.Disposable;generation:number};
/** Native research workbench: one owner daemon per selected project; selecting
 * main vs a historical task does not spawn a second scheduler or close the
 * other actor. No authority is available in ordinary research read panel. */
export class NativeResearchPanel implements vscode.Disposable{
 private current?:Current;private draining?:NativeResearchAgentClient;private opening?:AbortController;private disposed=false;
 constructor(private readonly extensionUri:vscode.Uri){}
 private async chooseActor(read:ApplicationClient,project:ResearchSummary,zh:boolean){
  const t=(a:string,b:string)=>zh?a:b;
  const options:NativeResearchSelection[]=[{kind:'coordinator',title:project.name,role:'coordinator'}];
  const header=await read.openResearchProgress(project);
  try{
   if(header.scheduleInitialized){let cursor:ResearchProgressCursor|undefined;
    for(let page=0;page<128;page++){
     const p=await read.readResearchProgress(header,{case:'tasks',value:{}},cursor);if(p.rows.case!=='tasks')throw Error('Task history unavailable');
     for(const row of p.rows.value.rows){const r=role(row.actualAttemptAgent?.role?.role??row.assignedRole?.role);if(selectionStatus.includes(row.status)&&!row.activeRun&&row.times?.lastRun&&r)options.push({kind:'manual',title:row.committedSummary?.title??row.title,role:r,taskId:row.id,taskRevision:row.revision})}
     if(!p.next)break;cursor=p.next;
    }
   }
  }finally{await read.releaseResearchProgress(header)}
  const pick=await vscode.window.showQuickPick(options.map(s=>({label:s.title,description:s.kind==='coordinator'?t('协调器','Coordinator'):t('历史任务后续对话','Historical task follow-up'),selection:s})),{title:t('选择研究对话','Choose research conversation')});return pick?.selection;
 }
 private async mainHistory(read:ApplicationClient,project:ResearchSummary,status:Readonly<NativeResearchStatus>):Promise<MainHistoryRead>{
  if(read.isClosed||!read.canReadCoordinatorProgress||!status.conversationId)return {messages:[],historyIssue:'unavailable'};
  const header=await read.openResearchProgress(project);
  try{
   const revision=Number(header.scope?.scheduleRevision??0n);if(!Number.isSafeInteger(revision)||revision<1)throw Error('Research view unavailable');
   const main=await readCoordinatorSnapshot(read,header,revision);if(main.main?.conversationId!==status.conversationId)throw Error('Coordinator source changed');
   const metadata={title:main.main.title??main.main.name,summary:main.main.summary,todos:main.main.todos.map(row=>({title:row.title,status:row.status as 'pending'|'running'|'done'|'invalidated',startMs:row.startMs,endMs:row.endMs,invalidatedMs:row.invalidatedMs}))};
   if(!read.canReadCoordinatorHistory)return {...metadata,messages:[],historyIssue:'unavailable'};
   let stored;try{stored=await readCoordinatorHistorySnapshot(read,header,main)}catch{return {...metadata,messages:[],historyIssue:'unavailable'}}
   return {...metadata,messages:stored.turns.flatMap(turn=>[{human:true,text:turn.userText,complete:true},...(turn.assistantText===undefined?[]:[{human:false,text:turn.assistantText,complete:true}])]),...((stored.availability!=='available')?{historyIssue:stored.availability}:stored.hasMore||stored.turns.some(t=>t.sourceTruncated)?{historyIssue:'limited' as const}:{})};
  }finally{await read.releaseResearchProgress(header)}
 }
 async open(scope:Scope|undefined,project:ResearchSummary|undefined,read:ApplicationClient|undefined){
  if(this.disposed||this.opening)return;
  if(this.draining&&!this.draining.workerExited)throw new RpcProblem('The previous research workers are still closing');
  if(!scope?.researchBase||!project||!read?.canReadProgress||!vscode.workspace.isTrusted||vscode.env.remoteName)throw new RpcProblem('Research owner requires a currently reviewed local research project');
  const abort=new AbortController();this.opening=abort;const alive=()=>!abort.signal.aborted&&!this.disposed&&vscode.workspace.isTrusted&&!read.isClosed;
  const zh=vscode.env.language.startsWith('zh'),locale=zh?'zh-CN':'en-US',t=(a:string,b:string)=>zh?a:b;
  let client:NativeResearchAgentClient|undefined,panel:vscode.WebviewPanel|undefined;
  const pickFolder=async(title:string)=>{const result=await vscode.window.showOpenDialog({title,canSelectFiles:false,canSelectFolders:true,canSelectMany:false,openLabel:t('选择','Select')});return result?.[0]?.scheme==='file'?result[0].fsPath:undefined};
  try{
   const old=this.current;
   if(old&&!old.client.isClosed&&(old.project.id!==project.id||old.project.generation!==project.generation||old.read!==read))throw new RpcProblem(t('先关闭当前研究的 Agent 面板。','Close the current research Agent panel first.'));
   const selection=await this.chooseActor(read,project,zh);if(!selection||!alive())return;
   if(old&&!old.client.isClosed){this.mount(old,selection,locale);old.panel.reveal();return}
   if(old)await this.closeCurrent();
   if(this.draining&&!this.draining.workerExited)throw new RpcProblem('The previous research workers are still closing');
   const projectRoot=await pickFolder(t('选定研究目录','Select exact research directory'));if(!projectRoot||!alive())return;
   const config=await pickFolder(t('Litshop 配置目录','Litshop configuration directory'));if(!config||!alive())return;
   const launch=await canonicalNativeResearchLaunch(scope,projectRoot,config);
   const proceed=t('连接','Connect');const okay=await vscode.window.showWarningMessage(t('打开研究 Agent 所有者会话？','Open native research owner session?'),{modal:true,detail:[project.name,t('研究：','Research: ')+launch.projectRoot,t('配置：','Config: ')+launch.configRoot,t('文献库（只读）：','Read-only library: ')+launch.library,t('程序：','Daemon: ')+launch.executable,t('独占当前研究的调度器；每次启动 Agent 前仍审核准确程序和能力。','Owns this project’s sole scheduler; each Agent launch still requires exact native review.')].join('\n')},proceed);
   if(okay!==proceed||!alive())return;
   client=await NativeResearchAgentClient.connect(launch,scope.researchBase,project,{
    chooseWorkflow:async()=>{
     if(!alive()||this.current?.client!==client)return;
     const values=[{label:t('任务标题及概要','Title and summary'),key:'metadata' as const,picked:true},{label:t('进度事项','Checklist'),key:'checklist' as const,picked:true},{label:t('分配任务及收回审批','Delegate and reclaim'),key:'delegate' as const,picked:true},{label:t('成果发布提案','Research result proposal'),key:'resultProposal' as const,picked:false}];
     const chosen=await vscode.window.showQuickPick(values,{canPickMany:true,title:t('协调器工作能力','Coordinator workflow capabilities'),placeHolder:t('不选择表示仅对话','Select none for conversation only')});if(!chosen||!alive()||this.current?.client!==client)return;
     return create(NativeResearchWorkflowSchema,{metadata:chosen.some(x=>x.key==='metadata'),checklist:chosen.some(x=>x.key==='checklist'),delegate:chosen.some(x=>x.key==='delegate'),resultProposal:chosen.some(x=>x.key==='resultProposal')});
    },confirmLaunch:async review=>{
     if(!alive()||this.current?.client!==client)return false;const start=t('启动','Start');
     const choice=await vscode.window.showWarningMessage(t('审核研究 Agent 启动','Review research Agent launch'),{modal:true,detail:this.reviewText(review,zh)},start);
     return choice===start&&alive()&&this.current?.client===client;
    },confirmResident:(review,view)=>confirmNativeResident(review,view,zh,()=>alive()&&this.current?.client===client),confirmGraph:(review,view)=>confirmNativeGraph(review,view,zh,()=>alive()&&this.current?.client===client),readMainHistory:s=>this.mainHistory(read,project,s)
   },abort.signal);
   if(!alive())return;
   const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');panel=vscode.window.createWebviewPanel('litshop.nativeResearch',project.name,vscode.ViewColumn.Active,{enableScripts:true,enableCommandUris:false,localResourceRoots:[root],retainContextWhenHidden:true});
   const owned:Current={project,read,client,panel,subs:[],generation:0};this.current=owned;
   owned.subs.push(panel.onDidDispose(()=>{if(this.current===owned)void this.closeCurrent()}));client.onClose(()=>{if(this.current===owned)owned.bridge?.unavailable()});this.mount(owned,selection,locale);
  }catch(e){if(this.current?.client===client&&client)await this.closeCurrent();else{panel?.dispose();await client?.dispose()}if(alive())throw e}
  finally{if(this.opening===abort)this.opening=undefined;if(client&&this.current?.client!==client)await client.dispose()}
 }
 private mount(current:Current,selection:NativeResearchSelection,locale:'zh-CN'|'en-US'){
  // Select before disposing the old bridge; if an exact review is in progress,
  // this rejects and leaves the existing actor/view intact.
  current.client.select(selection);current.bridge?.dispose();current.messageSub?.dispose();const gen=++current.generation;
  const zh=locale==='zh-CN',t=(a:string,b:string)=>zh?a:b,live=()=>this.current===current&&current.generation===gen&&!this.disposed&&vscode.workspace.isTrusted;
  const bridge=new NativeResearchBridge(current.client,locale,async choices=>{
   if(!live())return;if(!choices.length){void vscode.window.showInformationMessage(t('没有可用的 Agent 配置。','No eligible Agent profile.'));return}
   const picked=await vscode.window.showQuickPick(choices.map(p=>({label:p.name,description:roleName(p.role,zh),profile:p})),{title:t('选择 Agent','Choose Agent')});return live()?picked?.profile:undefined;
  },async()=>{
   if(!live())return;const text=await vscode.window.showInputBox({title:t('向协调器请求收回任务','Request Coordinator to reclaim task'),prompt:t('简述原因（协调器将决定是否恢复待分派）','Reason (Coordinator decides whether task returns to pending)'),validateInput:v=>!v.trim()||Buffer.byteLength(v)>1024||Array.from(v).length>128?t('请输入简短原因','Enter a short reason'):undefined});return live()?text:undefined;
  },s=>{if(live())void current.panel.webview.postMessage(s)},kind=>{
   if(!live())return;const msg={stale:t('操作未执行，状态已刷新。','Action not admitted; state refreshed.'),unavailable:t('研究状态不可用。','Research state unavailable.'),uncertain:t('操作结果未确认，请勿重发。','Action outcome unconfirmed; do not resend.'),'archive-failed':t('操作已受理，记录失败。请勿重发。','Action admitted; history write failed. Do not resend.')}[kind];void vscode.window.showWarningMessage(msg);if(kind!=='stale')void current.client.dispose();
  },async()=>{try{await showNativeGraphConfiguration(current.client,zh,live)}catch(error){if(!live())return;const code=error instanceof RpcProblem?error.code:undefined;if(code===-32162)return;void vscode.window.showWarningMessage(code===-32163?t('图可能已提交；请检查记录，勿重复操作。','Graph may have committed; inspect records, do not replay.'):code===-32161?t('图状态已变化，请重新查看。','Graph state changed; inspect it again.'):t('图操作未确认，请刷新后检查。','Graph action unconfirmed; refresh and inspect records.'))}},async()=>{try{await showNativeResidentConfiguration(current.client,zh,live)}catch(error){if(!live())return;const code=error instanceof RpcProblem?error.code:undefined;if(code===-32166)return;void vscode.window.showWarningMessage(code===-32167?t('核验操作可能已提交；请检查记录，勿重复操作。','Verification may have committed; inspect records, do not replay.'):code===-32165?t('核验状态已变化，请重新查看。','Verification state changed; inspect it again.'):t('核验操作未确认，请刷新后检查。','Verification action unconfirmed; refresh and inspect records.'))}});current.bridge=bridge;
  // One subscription for the current view; older callback generations are
  // inert on a typed actor switch. No command is sourced from the WebView.
  current.messageSub=current.panel.webview.onDidReceiveMessage(raw=>{if(live()&&current.bridge===bridge)void bridge.receive(raw)});
  const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview'),view=current.panel.webview,nonce=randomBytes(24).toString('base64'),source=view.cspSource,asset=(n:string)=>escape(view.asWebviewUri(vscode.Uri.joinPath(root,n)).toString());
  const policy=`default-src 'none'; connect-src 'none'; img-src ${source}; style-src ${source} 'unsafe-inline'; frame-src 'none'; script-src ${source} 'nonce-${nonce}';`;
  current.panel.title=selection.title;view.html=`<!doctype html><html lang="${locale}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${escape(policy)}">${['gallery.css','research.css','rich-content.css','api-statistics.css','native-research.css'].map(f=>`<link rel="stylesheet" href="${asset(f)}">`).join('')}<title>Litshop</title></head><body class="native-research-body"><main id="workspace"></main><script type="module" nonce="${nonce}" src="${asset('native-research-index.js')}"></script></body></html>`;
 }
 private reviewText(review:Readonly<ReviewNativeResearchAction>,zh:boolean){
  const t=(a:string,b:string)=>zh?a:b,l=review.launch!;const w=review.workflow;
  return [l.profileName,t('可执行文件：','Executable: ')+l.program,'SHA-256: '+l.executableSha256,t('参数：','Arguments: ')+JSON.stringify(l.argv),t('工作区：','Reviewed workspace: ')+l.workspace,t('工作目录：','Working directory: ')+(l.workingDirectory??t('临时目录','Disposable directory')),t('环境变量引用（无值）：','Environment references (no values): ')+l.environmentRefs.join(', '),t('网络：','Network: ')+l.networkSummary,t('输入文件：','Auxiliary inputs: ')+l.auxiliaryInputs.map(x=>x.path+' · '+x.sha256).join('\n'),t('配置：','Configuration: ')+l.configChoices.map(c=>c.id+': '+String(c.value.value)).join('\n'),...(l.customPrompt?[t('自定义提示词：','Custom prompt: ')+l.customPrompt]:[]),...(w?[t('工作能力：','Workflow capabilities: ')+[w.metadata?t('标题概要','Title and summary'):'',w.checklist?t('进度事项','Checklist'):'',w.delegate?t('任务分配及收回','Delegate and reclaim'):'',w.resultProposal?t('成果提案','Result proposal'):''].filter(Boolean).join(' / ')]:[]),...(review.systemPrompt?[t('系统提示词：','System prompt: ')+review.systemPrompt]:[]),...(review.sourceAttemptId?[t('历史任务（原记录保持不变）','Historical task (original record unchanged)')]:[]),...(review.priorManualRevision?[t('保留的后续对话版本：','Retained follow-up revision: ')+review.priorManualRevision]:[]),t('超时：','Timeout: ')+l.timeoutSeconds+' s',t('持续认证目录：','Persistent auth home: ')+(l.persistentAuthHome?t('是','Yes'):t('否','No')),t('ACP 是受信任本地程序，并非 OS 沙箱；当前认证挑战直接拒绝。','ACP is a trusted local program, not an OS sandbox; authentication challenges are denied by this lane.')].join('\n');
 }
 async closeCurrent(){const c=this.current;this.current=undefined;if(!c)return;c.bridge?.dispose();c.messageSub?.dispose();c.subs.forEach(x=>x.dispose());c.panel.dispose();this.draining=c.client;void c.client.whenExited().finally(()=>{if(this.draining===c.client)this.draining=undefined});await c.client.dispose()}
 close(){this.opening?.abort();this.opening=undefined;return this.closeCurrent()}
 dispose(){this.disposed=true;void this.close()}
}
