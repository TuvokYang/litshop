import * as vscode from 'vscode';
import type { ApplicationClient } from './rpc';
import { productionWebviewHtml } from './webview_security';
import { SharedResearchBridge } from './shared_research_bridge';

/** Official VS Code host for the shared ui/webview production component.
 * Native Literature/Research trees continue to supply the actual RPC reads.
 * This daemon version has no task/session snapshot contract, so never make
 * up a project/task/research message or enable an action from webview input. */
export class SharedResearchViewProvider implements vscode.WebviewViewProvider,vscode.Disposable{
  static readonly viewId='litshop.researchWorkbench';
  private active?:{view:vscode.WebviewView;bridge:SharedResearchBridge;subscriptions:vscode.Disposable[]};
  private disposed=false;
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
    const asset=(name:'index.js'|'gallery.css'|'research.css')=>view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString();
    const bridge=new SharedResearchBridge(message=>{void view.webview.postMessage(message);});
    const subscriptions=[
      view.webview.onDidReceiveMessage(raw=>{if(this.active?.bridge===bridge)bridge.receive(raw);}),
      view.onDidDispose(()=>{if(this.active?.view===view)this.release();}),
      view.onDidChangeVisibility(()=>{if(view.visible&&this.active?.view===view)this.refresh();}),
    ];
    this.active={view,bridge,subscriptions};
    try{
      const htmlBytes=await vscode.workspace.fs.readFile(vscode.Uri.joinPath(root,'index.html'));
      if(this.disposed||token.isCancellationRequested||generation!==this.generation||this.active?.view!==view)return;
      const template=new TextDecoder('utf-8',{fatal:true}).decode(htmlBytes);
      view.webview.html=productionWebviewHtml(template,{
        cspSource:view.webview.cspSource,scriptUri:asset('index.js'),styles:{'gallery.css':asset('gallery.css'),'research.css':asset('research.css')},
      });
      this.refresh();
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
    const client=this.client();
    current.view.description=!client||client.isClosed?'Connect to Litshop':!client.capabilities.researchRead?'No research root selected':'Task view requires a daemon task projection';
    current.bridge.clear();
  }
  private release(){
    const old=this.active;this.active=undefined;++this.generation;
    if(!old)return;old.bridge.dispose();old.subscriptions.forEach(s=>s.dispose());
  }
  dispose(){this.disposed=true;this.release();}
}
