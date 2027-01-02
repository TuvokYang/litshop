import {installAngularOwner} from './angular_owner_package';
import type {OwnerRuleLayer} from '../../../ui/webview/src/agent-settings-contract';
import * as vscode from 'vscode';
import {randomBytes} from 'node:crypto';
import {lstat,realpath} from 'node:fs/promises';
import {captureNativeOriginalEditor,type NativeOriginalDisplayWitness} from './native_resident_selection';
import {originalListRequest} from './native_resident_original_model';
import {create,toBinary} from '@bufbuild/protobuf';
import {canonicalNativeResearchLaunch,NativeResearchAgentClient,type NativeResearchSelection,type MainHistoryRead} from './native_research_agent';
import {confirmNativeResident,showNativeResidentConfiguration} from './native_resident_panel';
import {confirmNativeGraph,showNativeGraphConfiguration} from './native_graph_panel';
import {collectReplacementDraft,confirmNativeTaskReplacement} from './native_task_replacement_panel';
import {validReplacementWitness,replaceableStatus,type ReplacementWitness} from './native_task_replacement_model';
import {taskDisplayTitle} from '../../../ui/webview/src/contracts';
import {NativeResearchBridge} from './native_research_bridge';
import {RpcProblem,type ApplicationClient,type Scope} from './rpc';
import {NativeResidentOriginalScopeSchema,NativeResidentClaimSourceSchema,NativeResidentOriginalKind,type ReviewNativeResidentAction,NativeResearchWorkflowSchema,ResearchRole,ResearchTaskStatus,type NativeResidentOriginalDisplay,type NativeResearchProfileChoice,type ResearchSummary,type ResearchProgressCursor,type NativeResearchStatus,type ReviewNativeResearchAction,type NativeTaskReplacementResult} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {readCoordinatorSnapshot} from './coordinator_progress_model';
import {readCoordinatorHistorySnapshot} from './coordinator_history_model';
import type {Role} from '../../../ui/webview/src/contracts';
const escape=(s:string)=>s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
const role=(r?:ResearchRole):Exclude<Role,'coordinator'>|undefined=>({[ResearchRole.EXECUTOR]:'executor',[ResearchRole.VERIFIER]:'verifier',[ResearchRole.REVIEWER]:'reviewer',[ResearchRole.WRITER]:'writer',[ResearchRole.RESEARCHER]:'researcher'} as const)[r as 2|3|4|5|7];
const roleName=(r:ResearchRole,zh:boolean)=>({[ResearchRole.COORDINATOR]:zh?'协调器':'Coordinator',[ResearchRole.EXECUTOR]:zh?'执行器':'Executor',[ResearchRole.VERIFIER]:zh?'验证器':'Verifier',[ResearchRole.REVIEWER]:zh?'审查器':'Reviewer',[ResearchRole.WRITER]:zh?'写作':'Writer',[ResearchRole.RESEARCHER]:zh?'研究器':'Researcher'} as Record<number,string>)[r];
const selectionStatus=[ResearchTaskStatus.SUCCEEDED,ResearchTaskStatus.FAILED,ResearchTaskStatus.CANCELLED,ResearchTaskStatus.INTERRUPTED,ResearchTaskStatus.INVALIDATED];
type Current={project:ResearchSummary;read:ApplicationClient;client:NativeResearchAgentClient;panel:vscode.WebviewPanel;bridge?:NativeResearchBridge<NativeResearchProfileChoice>;subs:vscode.Disposable[];messageSub?:vscode.Disposable;generation:number;original?:{display:NativeResidentOriginalDisplay;witness:NativeOriginalDisplayWitness};pendingOriginal?:{editor:vscode.TextEditor;selected:ReturnType<typeof captureNativeOriginalEditor>;claim:string}};
/** Native research workbench: one owner daemon per selected project; selecting
 * main vs a historical task does not spawn a second scheduler or close the
 * other actor. No authority is available in ordinary research read panel. */
export class NativeResearchPanel implements vscode.Disposable{
 private current?:Current;private draining?:NativeResearchAgentClient;private opening?:AbortController;private disposed=false;
 private readonly editorSubscriptions:vscode.Disposable[];
 constructor(private readonly extensionUri:vscode.Uri,private readonly openReplacementHistory?:(project:ResearchSummary,receipt:NativeTaskReplacementResult)=>Promise<boolean>,private readonly rulesScopeChanged?:()=>void){
  this.editorSubscriptions=[vscode.window.onDidChangeActiveTextEditor(()=>this.originalContext()),vscode.workspace.onDidChangeTextDocument(e=>{if(e.document===vscode.window.activeTextEditor?.document)this.originalContext()}),vscode.workspace.onDidCloseTextDocument(()=>this.originalContext())];
  this.originalContext();
 }
 private originalContext(){
  const c=this.current,held=c?.original,doc=vscode.window.activeTextEditor?.document;
  void vscode.commands.executeCommand('setContext','litshop.originalDisplayActive',!!(c?.client.canOpenOriginalSource&&held&&doc&&!doc.isDirty&&!doc.isClosed&&doc.version===held.witness.documentVersion&&doc.uri.toString()===held.witness.displayUri&&vscode.workspace.isTrusted));
 }
 private originalReviewCurrent(c:Current|undefined,review:Readonly<ReviewNativeResidentAction>):boolean{
  if(review.request?.action.case!=='queueClaim')return true;
  if(!c||this.current!==c||!c.original||!c.pendingOriginal||vscode.window.activeTextEditor!==c.pendingOriginal.editor)return false;
  try{const p=c.pendingOriginal,v=review.request.action.value,now=captureNativeOriginalEditor(c.original.witness,p.editor),encode=(s:typeof now.source)=>Buffer.from(toBinary(NativeResidentClaimSourceSchema,create(NativeResidentClaimSourceSchema,s)));
   return v.referenceId===p.selected.referenceId&&v.selectedQuote===p.selected.selectedQuote&&v.claim===p.claim&&v.source!==undefined&&encode(v.source).equals(encode(p.selected.source))&&now.selectedQuote===p.selected.selectedQuote&&encode(now.source).equals(encode(p.selected.source));
  }catch{return false}
 }

 private async chooseActor(read:ApplicationClient,project:ResearchSummary,zh:boolean){
  const t=(a:string,b:string)=>zh?a:b;
  const options:NativeResearchSelection[]=[{kind:'coordinator',title:project.name,role:'coordinator'}];
  const header=await read.openResearchProgress(project);
  try{
   if(header.scheduleInitialized){let cursor:ResearchProgressCursor|undefined;
    for(let page=0;page<128;page++){
     const p=await read.readResearchProgress(header,{case:'tasks',value:{}},cursor);if(p.rows.case!=='tasks')throw Error('Task history unavailable');
     for(const row of p.rows.value.rows){
      const r=role(row.actualAttemptAgent?.role?.role??row.assignedRole?.role);
      if(!selectionStatus.includes(row.status)||row.activeRun||!row.times?.lastRun||!r)continue;
      const actual=row.actualAttemptAgent?.role;
      let replacementWitness:ReplacementWitness|undefined;
      if(actual&&replaceableStatus(row.status)){
       const candidate={taskId:row.id,revision:row.revision,attemptId:row.times.lastRun,authoredTitle:row.title,permanentTitle:row.permanentTitle,status:row.status,resultUsable:row.resultUsable,role:actual,profileName:row.actualAttemptAgent!.profileName,dependencies:[...row.dependencies],parentId:row.parentId};
       if(validReplacementWitness(candidate)&&actual.projectId===project.id&&actual.projectGeneration===project.generation)replacementWitness=candidate;
      }
      options.push({kind:'manual',title:taskDisplayTitle(row.title,row.permanentTitle),role:r,taskId:row.id,taskRevision:row.revision,...(replacementWitness?{replacementWitness}:{})});
     }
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
    },nativeOriginalEditor:vscode.workspace.isTrusted&&typeof vscode.workspace.openTextDocument==='function'&&typeof vscode.window.showTextDocument==='function',confirmResident:(review,view)=>confirmNativeResident(review,view,zh,()=>alive()&&this.current?.client===client&&this.originalReviewCurrent(this.current,review)),confirmGraph:(review,view)=>confirmNativeGraph(review,view,zh,()=>alive()&&this.current?.client===client),confirmReplacement:review=>confirmNativeTaskReplacement(review,zh,()=>alive()&&this.current?.client===client),readMainHistory:s=>this.mainHistory(read,project,s)
   },abort.signal);
   if(!alive())return;
   const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');panel=vscode.window.createWebviewPanel('litshop.nativeResearch',project.name,vscode.ViewColumn.Active,{enableScripts:true,enableCommandUris:false,localResourceRoots:[root],retainContextWhenHidden:true});
   const owned:Current={project,read,client,panel,subs:[],generation:0};this.current=owned;
   owned.subs.push(panel.onDidDispose(()=>{if(this.current===owned)void this.closeCurrent()}));client.onClose(()=>{if(this.current===owned){this.rulesScopeChanged?.();owned.bridge?.unavailable()}});this.mount(owned,selection,locale);
  }catch(e){if(this.current?.client===client&&client)await this.closeCurrent();else{panel?.dispose();await client?.dispose()}if(alive())throw e}
  finally{if(this.opening===abort)this.opening=undefined;if(client&&this.current?.client!==client)await client.dispose()}
 }
 /** Exact current native-selected project/task from the same reviewed
  * configuration directory. This is invoked only from the owner settings
  * panel host, never a WebView-supplied project ID or file path. */
 async readOwnerRuleLayers(configRoot:string):Promise<OwnerRuleLayer[]>{
  const c=this.current,generation=c?.generation;
  if(!c?.bridge||this.disposed||!vscode.workspace.isTrusted)return [];
  try{const rows=await c.bridge.runNativeRead(()=>c.client.readOwnerRules(configRoot,c.project.name,vscode.env.language.startsWith('zh')?'协调器':'Coordinator'));return this.current===c&&c.generation===generation&&!this.disposed?rows??[]:[]}
  catch{return []}
 }
 private mount(current:Current,selection:NativeResearchSelection,locale:'zh-CN'|'en-US'){
  // Select before disposing the old bridge; if an exact review is in progress,
  // this rejects and leaves the existing actor/view intact.
  current.client.select(selection);this.rulesScopeChanged?.();current.original=undefined;current.pendingOriginal=undefined;this.originalContext();current.bridge?.dispose();current.messageSub?.dispose();const gen=++current.generation;
  const zh=locale==='zh-CN',t=(a:string,b:string)=>zh?a:b,live=()=>this.current===current&&current.generation===gen&&!this.disposed&&vscode.workspace.isTrusted;
  const bridge=new NativeResearchBridge(current.client,locale,async choices=>{
   if(!live())return;if(!choices.length){void vscode.window.showInformationMessage(t('没有可用的 Agent 配置。','No eligible Agent profile.'));return}
   const picked=await vscode.window.showQuickPick(choices.map(p=>({label:p.name,description:roleName(p.role,zh),profile:p})),{title:t('选择 Agent','Choose Agent')});return live()?picked?.profile:undefined;
  },async()=>{
   if(!live())return;const text=await vscode.window.showInputBox({title:t('向协调器请求收回任务','Request Coordinator to reclaim task'),prompt:t('简述原因（协调器将决定是否恢复待分派）','Reason (Coordinator decides whether task returns to pending)'),validateInput:v=>!v.trim()||Buffer.byteLength(v)>1024||Array.from(v).length>128?t('请输入简短原因','Enter a short reason'):undefined});return live()?text:undefined;
  },s=>{if(live())void current.panel.webview.postMessage(s)},kind=>{
   if(!live())return;const msg={stale:t('操作未执行，状态已刷新。','Action not admitted; state refreshed.'),unavailable:t('研究状态不可用。','Research state unavailable.'),uncertain:t('操作结果未确认，请勿重发。','Action outcome unconfirmed; do not resend.'),'archive-failed':t('操作已受理，记录失败。请勿重发。','Action admitted; history write failed. Do not resend.')}[kind];void vscode.window.showWarningMessage(msg);if(kind!=='stale')void current.client.dispose();
  },async()=>{try{await showNativeGraphConfiguration(current.client,zh,live)}catch(error){if(!live())return;const code=error instanceof RpcProblem?error.code:undefined;if(code===-32162)return;void vscode.window.showWarningMessage(code===-32163?t('图可能已提交；请检查记录，勿重复操作。','Graph may have committed; inspect records, do not replay.'):code===-32161?t('图状态已变化，请重新查看。','Graph state changed; inspect it again.'):t('图操作未确认，请刷新后检查。','Graph action unconfirmed; refresh and inspect records.'))}},async()=>{try{await showNativeResidentConfiguration(current.client,zh,live,current.client.canOpenOriginalSource?d=>this.openOriginalDisplay(current,d,live):undefined)}catch(error){if(!live())return;const code=error instanceof RpcProblem?error.code:undefined;if(code===-32166)return;void vscode.window.showWarningMessage(code===-32167?t('核验操作可能已提交；请检查记录，勿重复操作。','Verification may have committed; inspect records, do not replay.'):code===-32165?t('核验状态已变化，请重新查看。','Verification state changed; inspect it again.'):t('核验操作未确认，请刷新后检查。','Verification action unconfirmed; refresh and inspect records.'))}},()=>this.replaceSelectedTask(current,zh,live));current.bridge=bridge;
  // One subscription for the current view; older callback generations are
  // inert on a typed actor switch. No command is sourced from the WebView.
  current.messageSub=current.panel.webview.onDidReceiveMessage(raw=>{if(live()&&current.bridge===bridge)void bridge.receive(raw)});
  const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview'),view=current.panel.webview,nonce=randomBytes(24).toString('base64'),source=view.cspSource,asset=(n:string)=>escape(view.asWebviewUri(vscode.Uri.joinPath(root,n)).toString());
  const policy=`default-src 'none'; connect-src 'none'; img-src ${source}; style-src ${source} 'unsafe-inline'; frame-src 'none'; script-src ${source} 'nonce-${nonce}';`;
  current.panel.title=selection.title;
  void installAngularOwner(view,root,'native-research',locale,live).then(angular=>{if(angular==='absent'&&live())view.html=`<!doctype html><html lang="${locale}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${escape(policy)}">${['gallery.css','research.css','rich-content.css','api-statistics.css','native-research.css'].map(f=>`<link rel="stylesheet" href="${asset(f)}">`).join('')}<title>Litshop</title></head><body class="native-research-body"><main id="workspace"></main><script type="module" nonce="${nonce}" src="${asset('native-research-index.js')}"></script></body></html>`;}).catch(()=>{if(live()){view.html='<!doctype html><html><body></body></html>';void vscode.window.showErrorMessage(t('研究界面加载失败。','Research interface could not load.'));}});
 }
 private async replaceSelectedTask(current:Current,zh:boolean,live:()=>boolean):Promise<'applied'|'cancelled'|'uncertain'>{
  const t=(a:string,b:string)=>zh?a:b;
  if(!live()||!current.client.canReplaceTask)return 'cancelled';
  const draft=await collectReplacementDraft(zh,live);if(!draft||!live()||!current.client.canReplaceTask)return 'cancelled';
  let result:NativeTaskReplacementResult;
  try{result=await current.client.replaceTask(draft)}
  catch(error){
   const code=error instanceof RpcProblem?error.code:undefined;
   if([-32168,-32169,-32170,-32602].includes(code??0)){
    if(code!==-32170&&live())void vscode.window.showWarningMessage(t('续接未执行，研究状态已变化或不可用。','Replacement not admitted; research changed or is unavailable.'));return 'cancelled';
   }
   this.rulesScopeChanged?.();if(live())void vscode.window.showWarningMessage(t('续接结果未确认，请检查历史，勿重复操作。','Replacement outcome unconfirmed; inspect history, do not replay.'));return 'uncertain';
  }
  // Durable receipt already independently verified. History navigation is
  // a separate read; its failure must never downgrade a committed result.
  if(live()){
   const open=t('查看旧任务历史','View archived task history');
   const notice=t('已归档旧任务并创建待执行后继任务，未启动。','Old task archived and pending successor created; not launched.');
   if(this.openReplacementHistory)void vscode.window.showInformationMessage(notice,open).then(async choice=>{
    if(choice!==open||!live())return;
    try{if(await this.openReplacementHistory!(current.project,result))return}catch{}
    if(live())void vscode.window.showWarningMessage(t('后继任务已保存；旧任务历史暂无法定位，请在研究看板查看。','Successor saved; archived history cannot be located from this view. Inspect the research board.'));
   });else void vscode.window.showInformationMessage(notice);
  }
  this.rulesScopeChanged?.();return 'applied';
 }
 private async openOriginalDisplay(c:Current,display:NativeResidentOriginalDisplay,live:()=>boolean){
  if(!live()||!c.client.canOpenOriginalSource||!display.choice||!display.source)return;c.original=undefined;this.originalContext();
  const file=display.displayFile,choice=display.choice;
  // The native client already validated the exact owner-created private root.
  // Recheck local file type and canonical path before native editor opening;
  // no arbitrary file URI, remote scheme or unmanaged original is accepted.
  const before=await lstat(file);if(!live()||!before.isFile()||before.isSymbolicLink()||BigInt(before.size)!==choice.byteLength||await realpath(file)!==file)throw Error('Native source display changed');
  const uri=vscode.Uri.file(file),doc=await vscode.workspace.openTextDocument(uri);
  if(!live()||doc.isDirty||doc.isClosed||doc.uri.toString()!==uri.toString()||doc.uri.scheme!=='file'||doc.uri.authority!==''||await realpath(file)!==file)throw Error('Native source display changed');
  const witness:NativeOriginalDisplayWitness={displayUri:uri.toString(),documentVersion:doc.version,referenceId:display.source.referenceId,unitId:display.unitId,unitRevision:display.unitRevision,attachmentId:choice.attachmentId,attachmentVersion:choice.attachmentVersion,originalSha256:choice.attachmentSha256,originalByteLength:Number(choice.byteLength),utf8BomBytes:display.utf8BomBytes===3?3:0,mediaType:choice.kind===NativeResidentOriginalKind.MARKDOWN?'text/markdown':'text/plain'};
  const editor=await vscode.window.showTextDocument(doc,{preview:false,viewColumn:vscode.ViewColumn.Beside});if(!live()||editor.document!==doc)return;
  c.original={display:structuredClone(display),witness};this.originalContext();
  // Native command only. The immutable source is not sent until a real
  // editor selection and a claim pass the separate existing reverse review.
  void vscode.window.showInformationMessage(vscode.env.language.startsWith('zh')?'已打开审核原文。选择文本后运行“Litshop: Submit Selected Evidence”。':'Reviewed original opened. Select text and run Litshop: Submit Selected Evidence.');
 }
 async submitOriginalEvidence(){
  const c=this.current,held=c?.original,bridge=c?.bridge,gen=c?.generation,editor=vscode.window.activeTextEditor,zh=vscode.env.language.startsWith('zh'),t=(a:string,b:string)=>zh?a:b;
  const live=()=>!!c&&this.current===c&&c.generation===gen&&c.original===held&&!this.disposed&&vscode.workspace.isTrusted&&c.client.canOpenOriginalSource;
  if(!c||!held||!bridge||!editor||!live()){void vscode.window.showInformationMessage(t('请先打开已审核原文并选择文本。','Open a reviewed original and select text first.'));return}
  let selected:ReturnType<typeof captureNativeOriginalEditor>;try{selected=captureNativeOriginalEditor(held.witness,editor)}catch{void vscode.window.showWarningMessage(t('原文或选区不再匹配，请重新打开。','Original or selection no longer matches; reopen it.'));return}
  try{
   const admitted=await bridge.runNativeExclusive(async()=>{
    if(!live())return;
    const claim=await vscode.window.showInputBox({title:t('提交科学主张核验','Submit scientific claim for assessment'),validateInput:v=>v.trim()&&Buffer.byteLength(v)<=4096&&!/[\u0000-\u001f\u007f-\u009f]/u.test(v)?undefined:t('请输入有效主张（最多 4096 字节）','Enter a valid claim (up to 4096 bytes)')});
    if(!claim||!live()||vscode.window.activeTextEditor!==editor)return;
    const actual=captureNativeOriginalEditor(held.witness,editor);const old=selected.source.locator,newRange=actual.source.locator;
    if(actual.selectedQuote!==selected.selectedQuote||old?.case!=='plaintext'||newRange?.case!=='plaintext'||old.value?.byteOffset!==newRange.value?.byteOffset||old.value?.byteLength!==newRange.value?.byteLength)throw Error('Selection changed');
    // A new actual resident view is mandatory; a stale display cannot be
    // rebound to a restarted actor or changed association/manifest.
    const view=await c.client.residentView();if(!live()||!held.display.source)throw Error('Original scope changed');
    const proof=originalListRequest(view,held.witness.referenceId,0,16);
    if(!Buffer.from(toBinary(NativeResidentOriginalScopeSchema,proof.scope)).equals(Buffer.from(toBinary(NativeResidentOriginalScopeSchema,held.display.source)))||proof.unitId!==held.witness.unitId||proof.unitRevision!==held.witness.unitRevision)throw Error('Original scope changed');
    c.pendingOriginal={editor,selected,claim};
    try{const result=await c.client.residentControl(view,{case:'queueClaim',value:{scope:proof.scope.actor,referenceId:selected.referenceId,source:selected.source,selectedQuote:selected.selectedQuote,claim}});
     if(result.outcome.case==='claimQueued'&&live())void vscode.window.showInformationMessage(t('主张已排队。','Claim queued.'));
    }finally{c.pendingOriginal=undefined}
   });if(!admitted&&live())void vscode.window.showInformationMessage(t('研究状态正在更新，请稍后操作。','Research state is updating; try again shortly.'));
  }catch(error){if(!live())return;const code=error instanceof RpcProblem?error.code:undefined;if(code===-32166)return;void vscode.window.showWarningMessage(code===-32167?t('操作可能已提交；请检查记录，勿重复操作。','Action may have committed; inspect records, do not replay.'):t('提交未确认，请检查原文与主张记录。','Submission unconfirmed; inspect the original and claim records.'))}
 }
 private reviewText(review:Readonly<ReviewNativeResearchAction>,zh:boolean){
  const t=(a:string,b:string)=>zh?a:b,l=review.launch!;const w=review.workflow;
  return [l.profileName,t('可执行文件：','Executable: ')+l.program,'SHA-256: '+l.executableSha256,t('参数：','Arguments: ')+JSON.stringify(l.argv),t('工作区：','Reviewed workspace: ')+l.workspace,t('工作目录：','Working directory: ')+(l.workingDirectory??t('临时目录','Disposable directory')),t('环境变量引用（无值）：','Environment references (no values): ')+l.environmentRefs.join(', '),t('网络：','Network: ')+l.networkSummary,t('输入文件：','Auxiliary inputs: ')+l.auxiliaryInputs.map(x=>x.path+' · '+x.sha256).join('\n'),t('配置：','Configuration: ')+l.configChoices.map(c=>c.id+': '+String(c.value.value)).join('\n'),...(l.customPrompt?[t('自定义提示词：','Custom prompt: ')+l.customPrompt]:[]),...(w?[t('工作能力：','Workflow capabilities: ')+[w.metadata?t('标题概要','Title and summary'):'',w.checklist?t('进度事项','Checklist'):'',w.delegate?t('任务分配及收回','Delegate and reclaim'):'',w.resultProposal?t('成果提案','Result proposal'):''].filter(Boolean).join(' / ')]:[]),...(review.systemPrompt?[t('系统提示词：','System prompt: ')+review.systemPrompt]:[]),...(review.sourceAttemptId?[t('历史任务（原记录保持不变）','Historical task (original record unchanged)')]:[]),...(review.priorManualRevision?[t('保留的后续对话版本：','Retained follow-up revision: ')+review.priorManualRevision]:[]),t('超时：','Timeout: ')+l.timeoutSeconds+' s',t('持续认证目录：','Persistent auth home: ')+(l.persistentAuthHome?t('是','Yes'):t('否','No')),t('ACP 是受信任本地程序，并非 OS 沙箱；当前认证挑战直接拒绝。','ACP is a trusted local program, not an OS sandbox; authentication challenges are denied by this lane.')].join('\n');
 }
 async closeCurrent(){const c=this.current;this.current=undefined;this.originalContext();if(!c)return;this.rulesScopeChanged?.();c.bridge?.dispose();c.messageSub?.dispose();c.subs.forEach(x=>x.dispose());c.panel.dispose();this.draining=c.client;void c.client.whenExited().finally(()=>{if(this.draining===c.client)this.draining=undefined});await c.client.dispose()}
 close(){this.opening?.abort();this.opening=undefined;return this.closeCurrent()}
 dispose(){this.disposed=true;this.editorSubscriptions.forEach(s=>s.dispose());void this.close()}
}
