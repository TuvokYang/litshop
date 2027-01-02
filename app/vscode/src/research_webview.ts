import {installAngularOwner} from './angular_owner_package';
import * as vscode from 'vscode';
import type { ApplicationClient } from './rpc';
import {ResearchEvidenceSelection,type ResearchSummary,type NativeTaskReplacementResult} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {readCoordinatorSnapshot} from './coordinator_progress_model';
import {readTaskHistorySnapshot,readCoordinatorHistorySnapshot} from './coordinator_history_model';
import {ResearchProgressModel} from './research_progress_model';
import { productionWebviewHtml } from './webview_security';
import { SharedResearchBridge,type HandoffNavigationResult } from './shared_research_bridge';
import {readHandoffSnapshot,readHandoffDetailSnapshot} from './handoff_history_model';
import type {HandoffQuery,HandoffNavigation,HandoffDetailQuery,HandoffRow} from '../../../ui/webview/src/handoff-presentation';
import type {ResearchSnapshot} from '../../../ui/webview/src/contracts';
import type {CoordinatorSnapshot} from '../../../ui/webview/src/coordinator-presentation';

/** Official VS Code host for the shared ui/webview production component.
 * Native Literature/Research trees continue to supply the actual RPC reads.
 * Only the capability-negotiated task/TODO read projection can populate the
 * shared component. No transcript, writable composer or agent command bridge. */
export class SharedResearchViewProvider implements vscode.WebviewViewProvider,vscode.Disposable{
  static readonly viewId='litshop.researchWorkbench';
  private active?:{view:vscode.WebviewView;bridge:SharedResearchBridge;subscriptions:vscode.Disposable[]};
  private disposed=false;
  private model=new ResearchProgressModel();
  private generation=0;
  constructor(private readonly extensionUri:vscode.Uri,private readonly client:()=>ApplicationClient|undefined){}
  async resolveWebviewView(view:vscode.WebviewView,_context:vscode.WebviewViewResolveContext,token:vscode.CancellationToken){
    this.release();
    const generation=++this.generation;
    if(this.disposed||token.isCancellationRequested)return;
    const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');
    // Only packaged source-built assets. No library/workspace roots, network,
    // command: URIs, or preview fixture scripts are available to this view.
    view.webview.options={enableScripts:true,enableCommandUris:false,localResourceRoots:[root]};
    const asset=(name:'index.js'|'gallery.css'|'research.css'|'rich-content.css'|'api-statistics.css')=>view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString();
    const bridge=new SharedResearchBridge(message=>{void view.webview.postMessage(message);},selection=>{void this.selectTask(selection);},query=>{if(this.active?.view!==view||this.disposed||!this.client()?.canReadProgress)return Promise.resolve(undefined);return this.model.inspectTaskCard(query)},reply=>{void view.webview.postMessage(reply)},async selection=>{
      const client=this.client(),held=this.model.reviewedBoardProject(selection.projectId,selection.viewRevision);if(!client?.canReadCoordinatorProgress||!held||this.active?.view!==view)return;
      const main=await readCoordinatorSnapshot(client,held.header,selection.viewRevision);if(main.main?.conversationId!==selection.conversationId||main.main.revision!==selection.mainRevision||this.client()!==client||this.model.snapshot!==held.snapshot||this.active?.view!==view)return;
      const history=client.canReadCoordinatorHistory?await readCoordinatorHistorySnapshot(client,held.header,main):undefined;
      if(this.client()!==client||this.model.snapshot!==held.snapshot||this.active?.view!==view)return;const handoffs=await this.readHandoffs(client,{projectId:main.projectId,generation:main.generation,viewRevision:main.viewRevision,participant:{kind:'coordinator',id:main.main.conversationId}},main);
      if(this.client()!==client||this.model.snapshot!==held.snapshot||this.active?.view!==view)return;return {snapshot:main,...(history?{history}:{}),...(handoffs?{handoffs}:{})};
    },message=>{void view.webview.postMessage(message)},(q,row)=>this.inspectHandoff(q,row,view),q=>this.navigateHandoff(q,view),async q=>{
      const client=this.client(),held=this.model.reviewedBoardProject(q.projectId,q.viewRevision);if(!client?.canReadResearchEvidence||!held||held.header.scope?.projectGeneration.toString()!==q.generation||this.active?.view!==view)return;
      const page=await client.readResearchEvidence(held.header,q.selection==='references'?ResearchEvidenceSelection.REFERENCES:ResearchEvidenceSelection.CLAIMS,q.offset);if(this.client()!==client||this.model.snapshot!==held.snapshot||this.active?.view!==view)return;return page;
    },message=>{void view.webview.postMessage(message)});
    const subscriptions=[
      view.webview.onDidReceiveMessage(raw=>{if(this.active?.bridge===bridge)bridge.receive(raw);}),
      view.onDidDispose(()=>{if(this.active?.view===view){this.release();this.reset();}}),
      view.onDidChangeVisibility(()=>{if(view.visible&&this.active?.view===view)this.refresh();}),
    ];
    this.active={view,bridge,subscriptions};
    try{
      const locale=vscode.env.language.toLowerCase().startsWith('zh')?'zh-CN':'en-US';
      const current=()=>!this.disposed&&!token.isCancellationRequested&&generation===this.generation&&this.active?.view===view;
      const angular=await installAngularOwner(view.webview,root,'research',locale,current);if(angular==='retired')return;
      if(angular==='absent'){const htmlBytes=await vscode.workspace.fs.readFile(vscode.Uri.joinPath(root,'index.html'));
      if(this.disposed||token.isCancellationRequested||generation!==this.generation||this.active?.view!==view)return;
      const template=new TextDecoder('utf-8',{fatal:true}).decode(htmlBytes);
      view.webview.html=productionWebviewHtml(template,{
        cspSource:view.webview.cspSource,scriptUri:asset('index.js'),styles:{'gallery.css':asset('gallery.css'),'research.css':asset('research.css'),'rich-content.css':asset('rich-content.css'),'api-statistics.css':asset('api-statistics.css')},
      });
      }
      this.refresh();
      if(this.model.snapshot&&!bridge.publish(this.model.snapshot))throw Error("Progress presentation invalid");void this.offerMain();void this.publishTaskHistory();
    }catch{
      if(this.active?.view===view&&!this.disposed){
        view.description='Shared component bundle unavailable';
        // A native description, not a second counterfeit workbench.
        view.webview.html='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'none\'"></head><body></body></html>';
        void vscode.window.showErrorMessage('Litshop shared research UI could not load. Build the extension from its official source bundle.');
      }
    }
  }
  refresh(){
    const current=this.active;if(!current||this.disposed)return;
    const client=this.client(),snapshot=this.model.snapshot;
    current.view.description=!client||client.isClosed?'Connect to Litshop':!client.capabilities.researchRead?'No research root selected':!client.canReadProgress?'Task view requires a daemon task projection':snapshot?undefined:'Select a research project';
  }
  /** Explicit tree selection; immutable server view fenced to project generation. */
  async selectProject(project:ResearchSummary){
    const client=this.client();
    if(!client?.canReadProgress||this.disposed)return;
    this.active?.bridge.clear();this.refresh();
    try{
      const snapshot=await this.model.selectProject(client,project);
      if(snapshot&&this.client()===client&&!this.disposed){
        if(this.active&&!this.active.bridge.publish(snapshot))throw Error("Progress presentation invalid");this.refresh();void this.offerMain();
      }
    }catch(e){this.progressFailed(e);}
  }
  /** Trusted native receipt action: reopen the actual read-only project,
   * select only its exact archived predecessor and verify the old attempt
   * before showing history. This is not a WebView selector or a new launch. */
  async openArchivedReplacement(project:ResearchSummary,receipt:NativeTaskReplacementResult):Promise<boolean>{
    const client=this.client();
    if(!client?.canReadProgress||this.disposed||!receipt.applied||receipt.projectId!==project.id||receipt.projectGeneration!==project.generation||receipt.newRevision!==receipt.sequence)return false;
    this.active?.bridge.clear();
    try{
      const board=await this.model.selectProject(client,project);
      if(!board||this.disposed||this.client()!==client||board.progress?.projectGeneration!==receipt.projectGeneration.toString())return false;
      const old=board.progress.tasks?.find(r=>r.id===receipt.oldTaskId);
      if(!old||old.status!=='invalidated'||old.taskRevision!==receipt.sequence.toString()||old.lastAttemptId!==receipt.oldAttemptId)return false;
      const detail=await this.model.selectTask(board.projectId,board.revision,old.id);
      if(!detail||this.disposed||this.client()!==client||detail.taskId!==old.id||detail.status!=='invalidated'||detail.progress?.taskRevision!==receipt.sequence.toString()||detail.progress.lastAttemptId!==receipt.oldAttemptId)return false;
      if(this.active&&!this.active.bridge.publish(detail))return false;
      this.refresh();void this.publishTaskHistory();return true;
    }catch{return false}
  }
  private async selectTask(selection:{projectId:string;expectedRevision:number;taskId:string}){
    const client=this.client();if(!client?.canReadProgress||this.disposed)return;
    try{
      const snapshot=await this.model.selectTask(selection.projectId,selection.expectedRevision,selection.taskId);
      if(snapshot&&this.client()===client&&!this.disposed){if(this.active&&!this.active.bridge.publish(snapshot))throw Error("Progress presentation invalid");this.refresh();void this.publishTaskHistory();}
    }catch(e){this.progressFailed(e);}
  }
  private base(q:HandoffDetailQuery):HandoffQuery{return {projectId:q.projectId,generation:q.generation,viewRevision:q.viewRevision,participant:q.participant}}
  private async readHandoffs(client:ApplicationClient,q:HandoffQuery,main?:CoordinatorSnapshot){
    if(!client.canReadHandoffHistory)return;
    const held=this.model.reviewedHandoffScope(q);if(!held)return;
    try{
      const coordinator=main??(client.canReadCoordinatorProgress?await readCoordinatorSnapshot(client,held.header,q.viewRevision):undefined);
      if(this.client()!==client||this.model.snapshot!==held.snapshot)return;
      const history=await readHandoffSnapshot(client,held.header,q,held.tasks,coordinator);
      if(this.client()===client&&this.model.snapshot===held.snapshot)return history;
    }catch{/* Handoff unavailability is not inferred delivery or history. */}
  }
  private async inspectHandoff(q:HandoffDetailQuery,row:HandoffRow,view:vscode.WebviewView){
    const client=this.client(),held=this.model.reviewedHandoffScope(this.base(q));
    if(!client?.canReadHandoffHistory||!held||this.active?.view!==view)return;
    try{const detail=await readHandoffDetailSnapshot(client,held.header,q,row);if(this.client()===client&&this.model.snapshot===held.snapshot&&this.active?.view===view)return detail}catch{/* unavailable */}
  }
  private async taskRecords(client:ApplicationClient,snapshot:ResearchSnapshot){
    const p=snapshot.progress;if(p?.selection!=='task'||!p.projectGeneration)return {};
    const attempt=p.lastAttemptId,held=attempt?this.model.reviewedTaskHistory(snapshot.projectId,p.projectGeneration,snapshot.revision,snapshot.taskId,attempt):undefined;
    let taskHistory;try{if(client.canReadTaskHistory&&attempt&&held)taskHistory=await readTaskHistorySnapshot(client,held.header,snapshot.taskId,attempt,held.claimRevision,snapshot.revision)}catch{/* no inferred transcript */}
    const handoffs=await this.readHandoffs(client,{projectId:snapshot.projectId,generation:p.projectGeneration,viewRevision:snapshot.revision,participant:{kind:'task',id:snapshot.taskId}});
    return {taskHistory,handoffs};
  }
  private async publishTaskHistory(){
    const active=this.active,client=this.client(),snapshot=this.model.snapshot;
    if(!active||!client||!snapshot||snapshot.progress?.selection!=='task')return;
    const records=await this.taskRecords(client,snapshot);
    if(this.active===active&&this.client()===client&&this.model.snapshot===snapshot){if(records.taskHistory)active.bridge.publishTaskHistory(records.taskHistory);if(records.handoffs)active.bridge.publishHandoffHistory(records.handoffs)}
  }
  private async navigateHandoff(q:HandoffNavigation,view:vscode.WebviewView):Promise<HandoffNavigationResult|undefined>{
    const client=this.client(),base=this.base(q),held=this.model.reviewedHandoffScope(base);
    if(!held||!client?.canReadHandoffHistory||this.active?.view!==view)return;
    try{
      if(q.target.kind==='task'){
        const task=await this.model.selectHandoffTask(base,q.target.id);if(!task||this.client()!==client||this.active?.view!==view)return;
        const records=await this.taskRecords(client,task);
        if(this.client()===client&&this.active?.view===view&&this.model.snapshot===task)return {task,...records};
      }else{
        if(!client.canReadCoordinatorProgress)return;
        const main=await readCoordinatorSnapshot(client,held.header,q.viewRevision);
        if(main.main?.conversationId!==q.target.id||this.client()!==client||this.active?.view!==view||this.model.snapshot!==held.snapshot)return;
        const board=this.model.boardForHandoffCoordinator(base);if(!board)return;
        const history=client.canReadCoordinatorHistory?await readCoordinatorHistorySnapshot(client,held.header,main):undefined;
        const handoffs=await this.readHandoffs(client,{...base,participant:{kind:'coordinator',id:q.target.id}},main);
        if(this.client()===client&&this.active?.view===view&&this.model.snapshot===board)return {main:{snapshot:main,history,handoffs}};
      }
    }catch{this.progressFailed(undefined)}
  }
  private async offerMain(){
    const active=this.active,client=this.client(),snapshot=this.model.snapshot;if(!active||!client?.canReadCoordinatorProgress||snapshot?.progress?.selection!=='project')return;
    const held=this.model.reviewedBoardProject(snapshot.projectId,snapshot.revision);if(!held)return;
    try{const main=await readCoordinatorSnapshot(client,held.header,snapshot.revision);if(this.active===active&&this.client()===client&&this.model.snapshot===snapshot&&main.main)active.bridge.offerMain(main)}catch{/* no inferred main or stale result */}
  }
  private progressFailed(error:unknown){
    if(this.disposed)return;
    this.active?.bridge.clear();void this.model.clear().catch(()=>undefined);if(this.active)this.active.view.description='Progress unavailable; refresh and select a project';
    // Do not display remote error strings; the user's next step is explicit.
    void vscode.window.showWarningMessage('Litshop research progress changed or could not be read. Refresh, then select the project again.');
    void error;
  }
  reset(){
    this.active?.bridge.clear();void this.model.clear().catch(()=>undefined);this.refresh();
  }
  private release(){
    const old=this.active;this.active=undefined;++this.generation;
    if(!old)return;old.bridge.dispose();old.subscriptions.forEach(s=>s.dispose());
  }
  dispose(){this.disposed=true;this.release();void this.model.clear().catch(()=>undefined);}
}
