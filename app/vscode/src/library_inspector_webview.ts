import * as vscode from 'vscode';
import type {ApplicationClient} from './rpc';
import type {ItemSummary} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {productionWebviewHtml,angularLibraryWebviewHtml} from './webview_security';
import {LibraryInspectorModel,LibraryInspectorBridge,type FieldReview} from './library_inspector_model';
import type {Locale} from '../../../ui/webview/src/library-contracts';
export class SharedLibraryInspectorProvider implements vscode.WebviewViewProvider,vscode.Disposable{
  static readonly viewId='litshop.libraryInspector';
  private active?:{view:vscode.WebviewView;bridge:LibraryInspectorBridge;subscriptions:vscode.Disposable[]};
  private model=new LibraryInspectorModel();
  private generation=0;
  private disposed=false;
  constructor(private readonly root:vscode.Uri,private readonly client:()=>ApplicationClient|undefined,private readonly canReview:()=>boolean,
              private readonly reviewField:(command:FieldReview,viewRevision:number)=>Promise<void>){}
  get locale():Locale{return vscode.env.language.toLowerCase().startsWith('zh')?'zh-CN':'en-US';}
  async resolveWebviewView(view:vscode.WebviewView,_context:vscode.WebviewViewResolveContext,token:vscode.CancellationToken){
    this.release();const ticket=++this.generation;
    if(this.disposed||token.isCancellationRequested)return;
    const root=vscode.Uri.joinPath(this.root,'dist','webview');
    view.webview.options={enableScripts:true,enableCommandUris:false,localResourceRoots:[root]};
    const uri=(name:string)=>view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString();
    const bridge=new LibraryInspectorBridge(message=>{void view.webview.postMessage(message);},(command,revision)=>{
      void this.reviewField(command,revision).catch(()=>{void vscode.window.showWarningMessage('Litshop field review could not proceed. Refresh the inspector and review the exact current item.');});
    });
    const subscriptions=[
      view.webview.onDidReceiveMessage(raw=>{if(this.active?.bridge===bridge)bridge.receive(raw);}),
      view.onDidDispose(()=>{if(this.active?.view===view){this.release();this.model.clear();}}),
      view.onDidChangeVisibility(()=>{if(view.visible&&this.active?.view===view)this.describe();}),
    ];
    this.active={view,bridge,subscriptions};
    try{
      // The optional Angular package is selected at explicit build time.
      // A broken opted-in package fails closed, rather than silently mixing renderers.
      let angular=false;
      const manifestUri=vscode.Uri.joinPath(root,'angular-library','owner.json');
      try {
        const marker=await vscode.workspace.fs.readFile(manifestUri);
        const text=new TextDecoder('utf-8',{fatal:true}).decode(marker);
        if(text!=='{"version":1,"owner":"library"}')throw Error('Unexpected Angular library package');
        angular=true;
      }catch(error){
        if(!(error instanceof vscode.FileSystemError&&error.code==='FileNotFound'))throw error;
      }
      if(this.disposed||token.isCancellationRequested||ticket!==this.generation||this.active?.view!==view)return;
      if(angular){
        for(const asset of ['main.js','styles.css']){
          const stat=await vscode.workspace.fs.stat(vscode.Uri.joinPath(root,'angular-library',asset));
          if(stat.type!==vscode.FileType.File||stat.size<=0||stat.size>1024*1024)throw Error('Missing Angular owner asset');
        }
        if(this.disposed||token.isCancellationRequested||ticket!==this.generation||this.active?.view!==view)return;
        view.webview.html=angularLibraryWebviewHtml({cspSource:view.webview.cspSource,scriptUri:uri('angular-library/main.js'),styleUri:uri('angular-library/styles.css'),locale:this.locale});
      }else{
        const bytes=await vscode.workspace.fs.readFile(vscode.Uri.joinPath(root,'library.html'));
        if(this.disposed||token.isCancellationRequested||ticket!==this.generation||this.active?.view!==view)return;
        view.webview.html=productionWebviewHtml(new TextDecoder('utf-8',{fatal:true}).decode(bytes),{
          variant:'library',cspSource:view.webview.cspSource,scriptUri:uri('library-index.js'),styles:{'gallery.css':uri('gallery.css'),'library.css':uri('library.css')},
        });
      }
      this.describe();if(this.model.snapshot&&!bridge.publish(this.model.snapshot))throw Error('Invalid inspector snapshot');
    }catch{
      if(this.active?.view===view&&!this.disposed){
        view.description='Shared inspector bundle unavailable';
        view.webview.html='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'none\'"></head><body></body></html>';
        void vscode.window.showErrorMessage('Litshop shared literature inspector could not load. Build its official source bundle.');
      }
    }
  }
  private describe(){
    if(this.active)this.active.view.description=this.model.snapshot?undefined:this.client()&&!this.client()!.isClosed?'Select a literature item':'Connect to Litshop';
  }
  async select(item:ItemSummary,requireSealed=false){
    const client=this.client();if(!client||client.isClosed||this.disposed)return;
    this.active?.bridge.clear();this.describe();
    try{
      const snapshot=await this.model.select(client,item,this.locale,this.canReview(),requireSealed);
      if(snapshot&&this.client()===client&&!this.disposed){if(this.active&&!this.active.bridge.publish(snapshot))throw Error('Invalid inspector projection');this.describe();}
    }catch{this.failure();}
  }
  async refresh(){
    const client=this.client();if(!client||client.isClosed||this.disposed){this.model.clear();this.active?.bridge.clear();this.describe();return;}
    // Immediately withdraw old intent authority while fetching the current item.
    this.active?.bridge.clear();
    try{
      const snapshot=await this.model.refresh(client,this.locale,this.canReview());
      if(snapshot&&this.client()===client&&!this.disposed){if(this.active&&!this.active.bridge.publish(snapshot))throw Error('Invalid inspector projection');}
      this.describe();
    }catch{this.failure();}
  }
  matches(client:ApplicationClient,command:FieldReview,viewRevision:number){return this.model.matches(client,viewRevision,command);}
  private failure(){this.model.clear();this.active?.bridge.clear();if(this.active)this.active.view.description='Item changed; select it again';}
  private release(){const old=this.active;this.active=undefined;++this.generation;if(old){old.bridge.dispose();old.subscriptions.forEach(s=>s.dispose());}}
  dispose(){this.disposed=true;this.model.clear();this.release();}
}
