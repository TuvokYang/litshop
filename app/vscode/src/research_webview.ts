import * as vscode from 'vscode';
import type { ApplicationClient } from './rpc';
import type {ResearchSummary} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {readCoordinatorSnapshot} from './coordinator_progress_model';
import {readTaskHistorySnapshot,readCoordinatorHistorySnapshot} from './coordinator_history_model';
import {ResearchProgressModel} from './research_progress_model';
import { productionWebviewHtml } from './webview_security';
import { SharedResearchBridge } from './shared_research_bridge';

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
      if(this.client()!==client||this.model.snapshot!==held.snapshot||this.active?.view!==view)return;return {snapshot:main,...(history?{history}:{})};
    },message=>{void view.webview.postMessage(message)});
    const subscriptions=[
      view.webview.onDidReceiveMessage(raw=>{if(this.active?.bridge===bridge)bridge.receive(raw);}),
      view.onDidDispose(()=>{if(this.active?.view===view){this.release();this.reset();}}),
      view.onDidChangeVisibility(()=>{if(view.visible&&this.active?.view===view)this.refresh();}),
    ];
    this.active={view,bridge,subscriptions};
    try{
      const htmlBytes=await vscode.workspace.fs.readFile(vscode.Uri.joinPath(root,'index.html'));
      if(this.disposed||token.isCancellationRequested||generation!==this.generation||this.active?.view!==view)return;
      const template=new TextDecoder('utf-8',{fatal:true}).decode(htmlBytes);
      view.webview.html=productionWebviewHtml(template,{
        cspSource:view.webview.cspSource,scriptUri:asset('index.js'),styles:{'gallery.css':asset('gallery.css'),'research.css':asset('research.css'),'rich-content.css':asset('rich-content.css'),'api-statistics.css':asset('api-statistics.css')},
      });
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
  private async selectTask(selection:{projectId:string;expectedRevision:number;taskId:string}){
    const client=this.client();if(!client?.canReadProgress||this.disposed)return;
    try{
      const snapshot=await this.model.selectTask(selection.projectId,selection.expectedRevision,selection.taskId);
      if(snapshot&&this.client()===client&&!this.disposed){if(this.active&&!this.active.bridge.publish(snapshot))throw Error("Progress presentation invalid");this.refresh();void this.publishTaskHistory();}
    }catch(e){this.progressFailed(e);}
  }
  private async publishTaskHistory(){
    const active=this.active,client=this.client(),snapshot=this.model.snapshot,p=snapshot?.progress;
    if(!active||!client?.canReadTaskHistory||!snapshot||p?.selection!=='task'||!p.projectGeneration||!p.lastAttemptId)return;
    const held=this.model.reviewedTaskHistory(snapshot.projectId,p.projectGeneration,snapshot.revision,snapshot.taskId,p.lastAttemptId);if(!held)return;
    try{const h=await readTaskHistorySnapshot(client,held.header,snapshot.taskId,p.lastAttemptId,held.claimRevision,snapshot.revision);if(this.active===active&&this.client()===client&&this.model.snapshot===snapshot)active.bridge.publishTaskHistory(h)}catch{/* no inferred transcript */}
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
