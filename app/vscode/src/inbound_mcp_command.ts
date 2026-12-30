// Native VS Code extension-host owner command. No Webview/message handler,
// command URI, externally supplied startup arguments or browser HTML.
import * as vscode from 'vscode';
import {InboundMcpOperation as Op,InboundMcpState as State,type InboundMcpEntry,type InboundMcpStatus}
  from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {NativeInboundMcpClient,canonicalInboundMcpLaunch,sameInboundMcpEntry,type NativeInboundMcpReview}
  from './inbound_mcp_native';
import {RpcProblem,type Scope} from './rpc';

const label=(zh:string,en:string)=>vscode.env.language.toLowerCase().startsWith('zh')?zh:en;
type Active={client:NativeInboundMcpClient;resource:string;busy:boolean;timer?:NodeJS.Timeout;shown:Set<string>};
function safeNative():boolean{return vscode.workspace.isTrusted&&vscode.env.uiKind===vscode.UIKind.Desktop&&!vscode.env.remoteName}
function detail(review:NativeInboundMcpReview):string|undefined{
  const e=review.entry;if(!e?.value.case)return undefined;
  const v=e.value.value;
  const lines=[label('客户端（自报）','Client (self-declared)')+': '+v.clientName,
    label('注册指纹','Registration fingerprint')+': '+v.clientRegistrationSha256,
    label('资源','Resource')+': '+review.resource,
    label('权限','Scope')+': '+v.scope];
  for(const c of v.collections)lines.push(label('集合','Collection')+': '+(c.displayPath??c.membershipKey)+' ['+c.membershipKey+'] / '+c.status);
  if(e.value.case==='pending'){
    const p=e.value.value;
    lines.push(label('回调','Redirect')+': '+p.redirectUri,
      label('附件原件','Original attachments')+': '+(p.attachmentReadAllowed?label('允许','Allowed'):label('不可读','Not allowed')),
      label('离线刷新','Offline refresh')+': '+(p.refreshAllowed?label('允许','Allowed'):label('否','No')),
      label('授权时长（秒）','Grant lifetime (seconds)')+': '+String(p.grantExpiresInSeconds));
    if(p.collections.length)lines.push(label('核验条目','Verified items')+': '+p.approvedItems.toString());
    else lines.push(label('整个文献库，只读','Entire reviewed library, read-only'));
  }else{
    lines.push(label('记录过期时间','Recorded expiration')+': '+new Date(Number(e.value.value.expiresUnixSeconds)*1000).toISOString(),
      label('已记录的授权；不代表当前服务允许写入。','Recorded authorization; this does not grant writes in the current service.'));
  }
  const text=lines.join('\n');
  // Native modal must display the whole reviewed scope. Never reduce a long
  // permission request to a summary and accept unseen capabilities.
  return text.length<=16000?text:undefined;
}

export class NativeInboundMcpCommand implements vscode.Disposable {
  private active?:Active;
  private opening?:AbortController;
  private openingClient?:NativeInboundMcpClient;
  private disposed=false;
  private closing?:Promise<void>;
  private current(a:Active){return this.active===a&&!a.client.isClosed&&!this.disposed&&safeNative()}
  async open(scope:Scope|undefined){
    if(this.disposed||this.opening||this.closing)return;
    if(!scope||!safeNative())throw new RpcProblem(label('请先连接本地文献库。','Connect a trusted local library first.'));
    if(this.active){await this.manage(this.active);return}
    const cancel=new AbortController();this.opening=cancel;
    let client:NativeInboundMcpClient|undefined;
    try{
      const selected=await vscode.window.showOpenDialog({canSelectFiles:false,canSelectFolders:true,canSelectMany:false,openLabel:label('选择授权目录','Select authorization directory'),title:label('MCP 本机私有授权目录','MCP private device-local authorization directory')});
      if(cancel.signal.aborted||!selected?.length)return;
      const uri=selected[0];if(uri.scheme!=='file'||uri.authority)throw new RpcProblem(label('请选择本地目录。','Choose a local directory.'));
      const port=await vscode.window.showInputBox({title:label('本机回环端口','Loopback port'),value:'34534',validateInput:v=>/^\d{4,5}$/.test(v)&&Number(v)>=1024&&Number(v)<=65535?undefined:label('1024–65535','1024–65535')});
      if(cancel.signal.aborted||port===undefined)return;
      const reviewed=await canonicalInboundMcpLaunch(scope,uri.fsPath,Number(port));
      const resource=`http://127.0.0.1:${reviewed.port}/mcp`;
      const start=label('启动','Start'),choice=await vscode.window.showWarningMessage(label('启动内置 MCP 服务？','Start embedded MCP service?'),{modal:true,detail:
        label('程序','Executable')+': '+reviewed.executable+'\n'+label('文献库','Library')+': '+reviewed.library+'\n'+label('授权目录','Authorization directory')+': '+reviewed.store+'\n'+resource+'\n\n'+
        label('仅回环、只读。新客户端必须单独确认；此目录内原有的离线授权保留。关闭工作台或 8 小时后停止服务。','Loopback only, read-only. New clients require separate approval; existing offline grants in this directory are retained. Service stops on disconnect or after 8 hours.')},start);
      if(choice!==start||cancel.signal.aborted||this.disposed||!safeNative())return;
      client=await NativeInboundMcpClient.connect(reviewed,cancel.signal);
      this.openingClient=client;
      if(cancel.signal.aborted||this.disposed||!safeNative())return;
      const first=await client.status();
      // This is the exact one-shot receipt of the preceding native modal,
      // not a permission flag from a web page. No second Start prompt.
      let used=false;
      const accepted=await client.control(first,Op.START,'',async r=>{
        if(used)return false;used=true;
        return r.operation===Op.START&&r.resource===resource&&!r.entry&&!cancel.signal.aborted&&!this.disposed&&safeNative();
      });
      if(!accepted||cancel.signal.aborted||this.disposed||!safeNative())return;
      const deadline=Date.now()+8000;
      for(;;){
        const v=await client.status();
        if(v.state===State.RUNNING)break;
        if(v.state!==State.STARTING||Date.now()>=deadline)throw new RpcProblem(label('MCP 服务启动失败。','MCP service did not start.'));
        await new Promise(r=>setTimeout(r,80));
        if(cancel.signal.aborted||this.disposed||!safeNative())return;
      }
      const a:Active={client,resource,busy:false,shown:new Set()};
      this.active=a;this.openingClient=undefined;client=undefined;
      a.client.onClose(()=>{if(this.active===a){this.active=undefined;clearTimeout(a.timer);if(!this.disposed)void vscode.window.showWarningMessage(label('MCP 服务已停止。','MCP service stopped.'));}});
      if(this.current(a)){
        void vscode.window.showInformationMessage(label('MCP 服务已启动：','MCP running: ')+resource);
        this.schedule(a);
      }
    }finally{
      if(client){if(this.openingClient===client)this.openingClient=undefined;await client.dispose();}
      if(this.opening===cancel)this.opening=undefined;
    }
  }
  private schedule(a:Active){
    if(!this.current(a)){if(this.active===a)void this.close();return;}
    clearTimeout(a.timer);a.timer=setTimeout(()=>void this.poll(a),400);
  }
  private async poll(a:Active){
    if(!this.current(a)){if(this.active===a)await this.close();return;}
    if(a.busy){this.schedule(a);return}
    a.busy=true;
    try{
      const v=await a.client.status('p:');
      if(!this.current(a))return;
      if(v.state!==State.RUNNING){await this.close();void vscode.window.showWarningMessage(label('MCP 服务已停止。','MCP service stopped.'));return}
      const all=new Set(v.entries.map(e=>e.id));
      a.shown.forEach(id=>{if(!all.has(id))a.shown.delete(id)});
      const pending=v.entries.find(e=>e.value.case==='pending'&&!a.shown.has(e.id));
      if(pending){a.shown.add(pending.id);await this.reviewPending(a,v,pending)}
    }catch(e){
      // Exact stale native review can be refreshed, never replayed.
      if(!(e instanceof RpcProblem&&e.code===-32091)&&this.active===a){
        await this.close();void vscode.window.showWarningMessage(label('MCP 已断开。','MCP disconnected.'));
      }
    }finally{a.busy=false;this.schedule(a)}
  }
  private async reviewPending(a:Active,view:InboundMcpStatus,entry:InboundMcpEntry){
    let nativeReview=false;
    const accepted=await a.client.control(view,Op.APPROVE,entry.id,async r=>{
      if(!this.current(a)||r.operation!==Op.APPROVE||!r.entry||!sameInboundMcpEntry(entry,r.entry))return false;
      nativeReview=true;
      const description=detail(r);
      if(!description)return false; // exact long scope cannot be safely displayed
      const allow=label('允许','Allow'),deny=label('拒绝','Deny');
      const choice=await vscode.window.showWarningMessage(label('MCP 连接授权','MCP connection authorization'),{modal:true,detail:description},allow,deny);
      return choice===allow&&this.current(a);
    });
    if(!this.current(a)||accepted||!nativeReview)return;
    // Closing or refusing the modal never grants access. Send a Deny for
    // that same still-current physical callback, if it still exists. Fresh
    // native view and reverse challenge are required; no approval replay.
    const fresh=await a.client.status('p:');
    const same=fresh.entries.find(e=>e.id===entry.id&&sameInboundMcpEntry(entry,e));
    if(same&&this.current(a))await a.client.control(fresh,Op.DENY,same.id,async r=>
      this.current(a)&&r.operation===Op.DENY&&!!r.entry&&sameInboundMcpEntry(same,r.entry));
  }
  private async manage(a:Active){
    if(!this.current(a)||a.busy)return;
    a.busy=true;clearTimeout(a.timer);
    try{
      let after='';
      for(;;){
        const v=await a.client.status(after);
        if(!this.current(a))return;
        if(v.state!==State.RUNNING){await this.close();return}
        type Pick=vscode.QuickPickItem&{action:'row'|'stop'|'next'|'first'|'pending';entry?:InboundMcpEntry};
        const items:Pick[]=[{label:label('停止','Stop'),action:'stop'},{label:label('待授权','Pending')+` (${v.pendingCount})`,action:'pending'}];
        for(const e of v.entries){
          if(e.value.case!=='grant'||e.value.value.revoked)continue;
          items.push({label:e.value.value.clientName,description:label('撤销授权','Revoke authorization'),detail:e.value.value.clientRegistrationSha256,action:'row',entry:e});
        }
        if(v.nextAfterId)items.push({label:label('下一页','Next'),action:'next'});
        if(after)items.push({label:label('首页','First page'),action:'first'});
        const choice=await vscode.window.showQuickPick(items,{title:'MCP · '+a.resource,matchOnDescription:true,matchOnDetail:true});
        if(!choice||!this.current(a))return;
        if(choice.action==='next'){after=v.nextAfterId;continue}
        if(choice.action==='first'){after='';continue}
        if(choice.action==='pending'){a.shown.clear();return}
        if(choice.action==='stop'){
          const stopped=await a.client.control(v,Op.STOP,'',async r=>{
            if(!this.current(a)||r.operation!==Op.STOP||r.entry)return false;
            const stop=label('停止','Stop');
            return await vscode.window.showWarningMessage(label('停止内置 MCP？','Stop embedded MCP?'),{modal:true,detail:a.resource},stop)===stop&&this.current(a);
          });
          if(stopped)await this.close();return;
        }
        const entry=choice.entry;if(!entry)return;
        const revoked=await a.client.control(v,Op.REVOKE,entry.id,async r=>{
          if(!this.current(a)||r.operation!==Op.REVOKE||!r.entry||!sameInboundMcpEntry(entry,r.entry))return false;
          const description=detail(r);if(!description)return false;
          const revoke=label('撤销','Revoke');
          return await vscode.window.showWarningMessage(label('撤销 MCP 授权？','Revoke MCP authorization?'),{modal:true,detail:description},revoke)===revoke&&this.current(a);
        });
        if(revoked)void vscode.window.showInformationMessage(label('MCP 授权已撤销。','MCP authorization revoked.'));
        return;
      }
    }finally{a.busy=false;this.schedule(a)}
  }
  close():Promise<void>{
    this.opening?.abort();this.opening=undefined;
    const a=this.active;this.active=undefined;
    const opening=this.openingClient;this.openingClient=undefined;
    if(!a&&!opening)return this.closing??Promise.resolve();
    if(a)clearTimeout(a.timer);
    const work=Promise.all([a?.client.dispose(),opening?.dispose()]).then(()=>{});this.closing=work.finally(()=>{this.closing=undefined});
    return this.closing;
  }
  dispose(){this.disposed=true;void this.close()}
}
