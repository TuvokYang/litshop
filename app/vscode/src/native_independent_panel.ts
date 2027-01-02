import {installAngularOwner} from './angular_owner_package';
import * as vscode from 'vscode';
import {randomBytes} from 'node:crypto';
import {canonicalNativeIndependentLaunch,NativeIndependentAgentClient,type NativeIndependentLaunch} from './native_independent_agent';
import {NativeIndependentBridge} from './native_independent_bridge';
import {RpcProblem,type Scope} from './rpc';
import type {NativeIndependentLaunchDetails} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
const escape=(s:string)=>s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
/** Real native ordinary chat. Native file pickers, exact review and auth method
 * selectors; untrusted provider text cannot supply paths or commands. */
export class NativeIndependentPanel implements vscode.Disposable{
 private current?:{panel:vscode.WebviewPanel;client:NativeIndependentAgentClient;bridge:NativeIndependentBridge;subscriptions:vscode.Disposable[]};
 private opening?:AbortController;private disposed=false;
 constructor(private readonly extensionUri:vscode.Uri){}
 async open(scope:Scope|undefined){
  if(this.disposed||this.opening)return;
  if(this.current&&!this.current.client.isClosed){this.current.panel.reveal();return}
  if(this.current)this.close();
  if(!scope||!vscode.workspace.isTrusted||vscode.env.remoteName)throw new RpcProblem('Ordinary Agent chat requires a trusted local Litshop connection');
  const cancel=new AbortController();this.opening=cancel;
  const zh=vscode.env.language.startsWith('zh'),locale=zh?'zh-CN':'en-US',label=(a:string,b:string)=>zh?a:b;
  let client:NativeIndependentAgentClient|undefined,panel:vscode.WebviewPanel|undefined;
  const alive=()=>!cancel.signal.aborted&&!this.disposed;
  const pickFolder=async(title:string)=>{const selected=await vscode.window.showOpenDialog({title,canSelectFiles:false,canSelectFolders:true,canSelectMany:false,openLabel:label('选择','Select')});return selected?.[0]?.scheme==='file'?selected[0].fsPath:undefined};
  try{
   const config=await pickFolder(label('Litshop 配置目录','Litshop configuration folder'));if(!config||!alive())return;
   const mode=await vscode.window.showQuickPick([{label:label('打开已有对话','Open saved conversation'),create:false},{label:label('允许新建对话工作区','Allow a new ordinary workspace'),create:true}],{title:label('独立对话','Standalone conversation')});
   if(!mode||!alive())return;
   const base=mode.create?await pickFolder(label('新对话工作区父目录','Parent folder for new conversation workspace')):undefined;
   if(mode.create&&!base||!alive())return;
   const launch=await canonicalNativeIndependentLaunch(scope,config,base);
   const open=label('连接','Connect'),confirm=await vscode.window.showInformationMessage(label('打开独立对话？','Open ordinary conversation?'),{modal:true,detail:
    label('程序：','Daemon: ')+launch.executable+'\n'+label('配置：','Config: ')+launch.configRoot+'\n'+label('文献库（只读）：','Library (read only): ')+launch.library+'\n'+(launch.workspaceBase?label('新对话工作区：','New workspace base: ')+launch.workspaceBase+'\n':'')+
    label('启动 Agent 之前仍需审核准确的程序和运行环境。','The exact Agent executable and environment are reviewed before launch.')},open);
   if(confirm!==open||!alive())return;
   client=await NativeIndependentAgentClient.connect(launch,{
    confirmLaunch:async r=>{
     if(!alive()||this.current?.client!==client||!vscode.workspace.isTrusted)return false;
     const approve=label('启动','Start');
     const choice=await vscode.window.showWarningMessage(label('审核 Agent 启动','Review Agent launch'),{modal:true,detail:launchDetail(r,locale)},approve);
     return choice===approve&&alive()&&vscode.workspace.isTrusted&&this.current?.client===client;
    },
    selectAuth:async choices=>{
     if(!alive()||this.current?.client!==client||!vscode.workspace.isTrusted)return;
     const selected=await vscode.window.showQuickPick(choices.map(c=>({label:c.name,choice:c})),{title:label('选择 Agent 的认证方式（可取消）','Choose Agent authentication method (or cancel)'),placeHolder:label('不在 Litshop 输入密钥','No credentials are entered into Litshop')});
     if(!alive()||!vscode.workspace.isTrusted||this.current?.client!==client)return;
     return selected?.choice.selectionId;
    }
   },cancel.signal);
   // Native selection only. A browser cannot select an arbitrary chat,
   // workspace path or profile; the exact issued catalog row is used.
   if(mode.create){await client.createChat()}
   else{
    let before:bigint|undefined,selected=false;
    for(let count=0;count<256&&alive();count++){
     const page=await client.chats(before);
     const items=[...page.chats.map(row=>({label:row.title||label('新对话','New conversation'),description:row.workspaceReady?undefined:label('工作区失联','Workspace unavailable'),row})),...(page.nextBefore?[{label:label('更多','More'),description:undefined,row:undefined}]:[])];
     if(!items.length){void vscode.window.showInformationMessage(label('没有可用对话。','No saved conversations.'));return}
     const choice=await vscode.window.showQuickPick(items,{title:label('选择独立对话','Choose ordinary conversation')});if(!choice)return;
     if(choice.row){if(!choice.row.workspaceReady)throw new RpcProblem('Selected workspace unavailable');await client.selectChat(choice.row);selected=true;break}
     if(!page.nextBefore)return;before=BigInt(page.nextBefore);
    }
    if(!selected)return;
   }
   if(!alive())return;
   const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');
   panel=vscode.window.createWebviewPanel('litshop.independentChat',label('独立对话','Standalone conversation'),vscode.ViewColumn.Active,{enableScripts:true,enableCommandUris:false,localResourceRoots:[root],retainContextWhenHidden:true});
   const owned=client,view=panel;
   const bridge=new NativeIndependentBridge(owned,locale,async profiles=>{
    if(!alive()||this.current?.client!==owned)return;
    if(!profiles.length){void vscode.window.showInformationMessage(label('没有可用 Agent 配置。','No eligible Agent profiles.'));return}
    const selected=await vscode.window.showQuickPick(profiles.map(p=>({label:p.name,profile:p})),{title:label('选择 Agent','Choose Agent')});
    return alive()&&this.current?.client===owned?selected?.profile:undefined;
   },message=>{if(this.current?.client===owned)void view.webview.postMessage(message)},kind=>{
    if(this.current?.client!==owned)return;
    if(kind==='stale'){void vscode.window.showInformationMessage(label('操作未执行，状态已刷新。','Action not admitted; state refreshed.'));return}
    const message=kind==='archive-failed'?label('操作已受理，记录失败。请勿重发。','Action admitted; history write failed. Do not resend.'):kind==='uncertain'?label('操作结果未确认。请勿重发。','Action outcome unconfirmed. Do not resend.'):label('状态不可用，请重新打开对话。','Conversation unavailable; reopen to inspect.');
    void vscode.window.showWarningMessage(message);void owned.dispose();
   });
   const subscriptions=[view.webview.onDidReceiveMessage(raw=>{if(this.current?.bridge===bridge&&vscode.workspace.isTrusted)void bridge.receive(raw)}),view.onDidDispose(()=>{if(this.current?.panel===view)this.close()})];
   this.current={panel:view,client:owned,bridge,subscriptions};owned.onClose(()=>{if(this.current?.client===owned)bridge.unavailable()});
   const nonce=randomBytes(24).toString('base64'),source=view.webview.cspSource;
   const asset=(name:string)=>escape(view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString());
   const policy=`default-src 'none'; connect-src 'none'; img-src ${source}; style-src ${source} 'unsafe-inline'; frame-src 'none'; script-src ${source} 'nonce-${nonce}';`;
   const angular=await installAngularOwner(view.webview,root,'independent',locale,()=>alive()&&this.current?.client===owned);
   if(angular==='retired')return;
   if(angular==='absent')view.webview.html=`<!doctype html><html lang="${locale}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${escape(policy)}">${['gallery.css','research.css','rich-content.css','api-statistics.css','browser.css','native-independent.css'].map(f=>`<link rel="stylesheet" href="${asset(f)}">`).join('')}<title>Litshop</title></head><body class="native-independent-body"><main id="workspace"></main><script type="module" nonce="${nonce}" src="${asset('native-independent-index.js')}"></script></body></html>`;
  }catch(e){if(this.current?.client===client)this.close();else{panel?.dispose();await client?.dispose()}if(alive())throw e}
  finally{if(this.opening===cancel)this.opening=undefined;if(!this.current||this.current.client!==client)await client?.dispose();}
 }
 close(){
  this.opening?.abort();this.opening=undefined;const current=this.current;this.current=undefined;
  if(!current)return Promise.resolve();
  current.bridge.dispose();current.subscriptions.forEach(d=>d.dispose());current.panel.dispose();return current.client.dispose();
 }
 dispose(){this.disposed=true;void this.close()}
}
function launchDetail(r:NativeIndependentLaunchDetails,locale:'zh-CN'|'en-US'){
 const zh=locale==='zh-CN',t=(a:string,b:string)=>zh?a:b;
 const choices=r.configChoices.map(c=>c.id+': '+String(c.value.value)).join('\n');
 return [r.profileName+' · '+r.profileRevision,t('程序：','Executable: ')+r.program,'SHA-256: '+r.executableSha256,t('参数：','Arguments: ')+JSON.stringify(r.argv),t('工作区：','Workspace: ')+r.workspace,
  t('工作目录：','Working directory: ')+(r.workingDirectory??t('临时目录','Disposable directory')),t('环境变量引用（无值）：','Environment references (no values): ')+r.environmentRefs.join(', '),
  t('网络：','Network: ')+r.networkSummary,t('输入文件：','Auxiliary inputs: ')+r.auxiliaryInputs.map(i=>i.path+' · '+i.sha256).join('\n'),
  t('配置：','Config choices: ')+choices,...(r.customPrompt?[t('自定义提示词：','Custom prompt: ')+r.customPrompt]:[]),
  t('持续认证目录：','Persistent auth home: ')+(r.persistentAuthHome?t('是','Yes'):t('否','No')),t('超时：','Timeout: ')+r.timeoutSeconds+' s',
  r.osContained?t('已报告 OS 隔离','OS isolation reported'):t('ACP 是本地受信任程序，并非 OS 沙箱。','ACP is a trusted local process, not an OS sandbox.')].join('\n');
}
