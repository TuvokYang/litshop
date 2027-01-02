import {installAngularOwner} from './angular_owner_package';
import type {OwnerRuleLayer} from '../../../ui/webview/src/agent-settings-contract';
import * as vscode from 'vscode';
import {randomBytes} from 'node:crypto';
import {canonicalAgentSettingsLaunch,NativeAgentSettingsClient} from './agent_settings_native';
import {NativeAgentSettingsBridge} from './agent_settings_bridge';
import {RpcProblem,type Scope} from './rpc';
const escape=(s:string)=>s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
/** Independent native VS Code panel. The config root is selected/reviewed
 * outside the webview. Every role change is independently confirmed by a
 * native modal, not a postMessage-supplied approval boolean. Closing the
 * panel/disconnecting the library kills the dedicated private child. */
export class NativeAgentSettingsPanel implements vscode.Disposable{
  private current?:{panel:vscode.WebviewPanel;client:NativeAgentSettingsClient;bridge:NativeAgentSettingsBridge;subscriptions:vscode.Disposable[]};
  private opening?:AbortController;
  private disposed=false;
  constructor(private readonly extensionUri:vscode.Uri,private readonly readScopedRules?:(configRoot:string)=>Promise<OwnerRuleLayer[]>){}
  async open(scope:Scope|undefined){
    if(this.disposed||this.opening)return;
    if(this.current&&!this.current.client.isClosed){this.current.panel.reveal();void this.current.bridge.refreshScopedRules();return;}
    if(this.current)this.close();
    if(!scope)throw new RpcProblem('Connect to Litshop first');
    if(!vscode.workspace.isTrusted||vscode.env.remoteName)throw new RpcProblem('Owner settings require trusted local VS Code');
    const cancel=new AbortController();this.opening=cancel;
    const zh=vscode.env.language.startsWith('zh'),locale=zh?'zh-CN':'en-US';
    const label=(cn:string,en:string)=>zh?cn:en;
    let ownedClient:NativeAgentSettingsClient|undefined,panel:vscode.WebviewPanel|undefined;
    try{
      const picked=await vscode.window.showOpenDialog({canSelectFiles:false,canSelectFolders:true,canSelectMany:false,openLabel:label('选择配置目录','Select configuration folder')});
      if(!picked?.length||picked[0].scheme!=='file'||cancel.signal.aborted)return;
      const access=await vscode.window.showQuickPick([{label:label('只读','Read only'),write:false},{label:label('审核角色变更','Review role changes'),write:true}],{title:label('Agent 配置','Agent settings')});
      if(!access||cancel.signal.aborted)return;
      const reviewed=await canonicalAgentSettingsLaunch(scope,picked[0].fsPath,access.write);
      const action=label('连接','Connect');
      const confirm=await vscode.window.showInformationMessage(label('打开本地 Agent 配置？','Open local Agent settings?'),{modal:true,detail:
        label('配置目录：','Configuration: ')+reviewed.configRoot+'\n'+label('程序：','Executable: ')+reviewed.executable+'\n'+label('文献库（只读）：','Library (read-only): ')+reviewed.library+'\n'+(access.write?label('角色变更逐次确认。','Every role change is separately confirmed.'):label('只读。','Read only.'))+'\n'+label('不运行 Agent，不联网。','No Agent launch or network access.')},action);
      if(confirm!==action||cancel.signal.aborted||this.disposed)return;
      const roleNames={coordinator:label('协调','Coordinator'),executor:label('执行','Executor'),verifier:label('验证','Verifier'),writer:label('写作','Writer'),reviewer:label('审查','Reviewer'),translator:label('翻译','Translator'),assistant:label('助手','Assistant'),researcher:label('研究器','Researcher')};
      ownedClient=await NativeAgentSettingsClient.connect(reviewed,{confirm:async r=>{
        if(cancel.signal.aborted||this.disposed||!this.current||this.current.client!==ownedClient)return false;
        const approve=label('批准','Approve');
        const decision=await vscode.window.showInformationMessage(label('确认角色变更？','Confirm role change?'),{modal:true,detail:`${r.profileName}\n${roleNames[r.role]}: ${r.previous?'✓':'—'} → ${r.enabled?'✓':'—'}\n`+label('仅变更角色资格，不授予工具或执行权限。','Changes role eligibility only; no tool or execution grant.')},approve);
        return decision===approve&&!cancel.signal.aborted&&!this.disposed&&this.current?.client===ownedClient;
      }},cancel.signal);
      if(cancel.signal.aborted||this.disposed){await ownedClient.dispose();return}
      const root=vscode.Uri.joinPath(this.extensionUri,'dist','webview');
      panel=vscode.window.createWebviewPanel('litshop.agentSettings',label('Agent 配置','Agent settings'),vscode.ViewColumn.Beside,{enableScripts:true,enableCommandUris:false,localResourceRoots:[root],retainContextWhenHidden:true});
      const client=ownedClient,view=panel;
      const bridge=new NativeAgentSettingsBridge(client,locale,message=>{void view.webview.postMessage(message)},kind=>{
        const msg=kind==='committed-refresh-failed'?label('角色已更新，刷新失败。','Role updated; refresh unavailable.'):kind==='unavailable'?label('配置不可用。','Settings unavailable.'):label('角色变更结果未确认，请重新查看配置。','Role change outcome unconfirmed; reopen settings.');
        void vscode.window.showWarningMessage(msg);
      },this.readScopedRules?()=>this.readScopedRules!(reviewed.configRoot):undefined);
      const subscriptions=[
        view.webview.onDidReceiveMessage(raw=>{if(this.current?.bridge===bridge)void bridge.receive(raw)}),
        view.onDidDispose(()=>{if(this.current?.panel===view)this.close()}),
      ];
      this.current={panel:view,client,bridge,subscriptions};
      client.onClose(()=>{if(this.current?.client===client)this.close()});
      // No network, command URIs, local program/config/library paths or
      // alternate HTML sources enter this panel. Packaged assets only.
      const nonce=randomBytes(24).toString('base64'),source=view.webview.cspSource;
      const asset=(name:string)=>escape(view.webview.asWebviewUri(vscode.Uri.joinPath(root,name)).toString());
      const policy=`default-src 'none'; connect-src 'none'; img-src ${source}; style-src ${source}; script-src ${source} 'nonce-${nonce}';`;
      const angular=await installAngularOwner(view.webview,root,'settings',locale,()=>!cancel.signal.aborted&&!this.disposed&&this.current?.panel===view);
      if(angular==='retired')return;
      if(angular==='absent')view.webview.html=`<!doctype html><html lang="${locale}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${escape(policy)}"><link rel="stylesheet" href="${asset('agent-settings.css')}"><title>Agent settings</title></head><body class="agent-settings-native-body"><main id="agent-settings"></main><script type="module" nonce="${nonce}" src="${asset('agent-settings-index.js')}"></script></body></html>`;
    }catch(error){
      if(this.current?.client===ownedClient)this.close();else{panel?.dispose();await ownedClient?.dispose();}
      if(!cancel.signal.aborted)throw error;
    }finally{if(this.opening===cancel)this.opening=undefined;}
  }
  invalidateScopedRules(){this.current?.bridge.invalidateScopedRules()}
  close(){
    this.opening?.abort();this.opening=undefined;
    const current=this.current;this.current=undefined;if(!current)return;
    current.bridge.dispose();current.subscriptions.forEach(d=>d.dispose());current.panel.dispose();void current.client.dispose();
  }
  dispose(){this.disposed=true;this.close()}
}
