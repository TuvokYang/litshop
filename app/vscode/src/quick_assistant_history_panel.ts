import {installAngularOwner} from './angular_owner_package';
import * as vscode from 'vscode';
import {randomBytes} from 'node:crypto';
import {canonicalNativeIndependentLaunch} from './native_independent_agent';
import {QuickAssistantHistoryClient} from './quick_assistant_history_client';
import {QuickAssistantHistoryBridge} from './quick_assistant_history_bridge';
import {RpcProblem,type Scope} from './rpc';
const escape=(s:string)=>s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
const ready=(v:unknown)=>typeof v==='object'&&v!==null&&!Array.isArray(v)&&Object.keys(v).length===2&&Object.hasOwn(v,'version')&&Object.hasOwn(v,'type')&&(v as {version:unknown}).version===1&&(v as {type:unknown}).type==='quickAssistant.archiveReady';
/** Owner-selected read-only history. No profile, live composer, path argument,
 * launch/approval bridge or arbitrary request is available in the WebView. */
export class QuickAssistantHistoryPanel implements vscode.Disposable{
 private opening?:AbortController;private disposed=false;
 private current?:{panel:vscode.WebviewPanel;client:QuickAssistantHistoryClient;bridge:QuickAssistantHistoryBridge;subscriptions:vscode.Disposable[]};
 constructor(private readonly extensionUri:vscode.Uri){}
 async open(scope:Scope|undefined){
  if(this.disposed||this.opening)return;
  if(this.current&&!this.current.client.isClosed){this.current.panel.reveal();return;}if(this.current)await this.close();
  if(!scope||!vscode.workspace.isTrusted||vscode.env.remoteName)throw new RpcProblem('Assistant history requires a trusted local Litshop connection');
  const cancel=new AbortController();this.opening=cancel;const alive=()=>!this.disposed&&!cancel.signal.aborted;
  const zh=vscode.env.language.startsWith('zh'),label=(a:string,b:string)=>zh?a:b;
  let client:QuickAssistantHistoryClient|undefined,panel:vscode.WebviewPanel|undefined;
  try{
   const selected=await vscode.window.showOpenDialog({title:label('选择 Litshop 配置目录','Choose Litshop configuration folder'),canSelectFiles:false,canSelectFolders:true,canSelectMany:false});
   const uri=selected?.[0];if(uri?.scheme!=='file'||!alive())return;
   const launch=await canonicalNativeIndependentLaunch(scope,uri.fsPath);if(!alive())return;
   const open=label('只读打开','Open read-only');const approval=await vscode.window.showInformationMessage(label('打开助手归档历史？','Open archived Assistant history?'),{modal:true,detail:label('文献库：','Library: ')+launch.library+'\n'+label('历史配置目录：','History folder: ')+launch.configRoot+'\n'+label('仅查看已归档对话和成果列表，不启动 Agent 或修改文件。','Read finalized conversations and artifact metadata only. No Agent starts or file changes.')},open);
   if(approval!==open||!alive())return;
   client=await QuickAssistantHistoryClient.connect(launch,cancel.signal);if(!alive())return;
   const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');
   panel=vscode.window.createWebviewPanel('litshop.quickAssistantHistory',label('助手历史','Assistant history'),vscode.ViewColumn.Active,{enableScripts:true,localResourceRoots:[root],retainContextWhenHidden:false});
   const view=panel,owned=client;const bridge=new QuickAssistantHistoryBridge(owned,state=>{if(this.current?.client===owned)void view.webview.postMessage(state)});
   const subscriptions=[view.onDidDispose(()=>{if(this.current?.client===owned)void this.close();}),view.webview.onDidReceiveMessage((raw:unknown)=>{if(this.current?.client!==owned)return;if(ready(raw))void bridge.start();else void bridge.receive(raw);})];
   this.current={panel:view,client:owned,bridge,subscriptions};
   const nonce=randomBytes(24).toString('base64'),source=view.webview.cspSource;const asset=(name:string)=>escape(view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString());
   const policy=`default-src 'none'; connect-src 'none'; img-src ${source}; style-src ${source}; frame-src 'none'; script-src ${source} 'nonce-${nonce}';`;
   const angular=await installAngularOwner(view.webview,root,'quick-history',zh?'zh-CN':'en-US',()=>alive()&&this.current?.client===owned);
   if(angular==='retired')return;
   if(angular==='absent')view.webview.html=`<!doctype html><html lang="${zh?'zh-CN':'en-US'}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${escape(policy)}"><link rel="stylesheet" href="${asset('quick-assistant-history.css')}"><title>Litshop</title></head><body class="quick-history-body"><main id="workspace"></main><script type="module" nonce="${nonce}" src="${asset('quick-assistant-history-index.js')}"></script></body></html>`;
  }catch(e){if(this.current?.client===client)await this.close();else{panel?.dispose();await client?.dispose();}if(alive())throw e;}
  finally{if(this.opening===cancel)this.opening=undefined;if(!this.current||this.current.client!==client)await client?.dispose();}
 }
 async close(){this.opening?.abort();this.opening=undefined;const c=this.current;this.current=undefined;if(!c)return;c.bridge.dispose();c.subscriptions.forEach(d=>d.dispose());c.panel.dispose();await c.client.dispose();}
 dispose(){this.disposed=true;void this.close();}
}
