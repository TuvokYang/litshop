// Private native extension-host transport only. Never forward these messages,
// launch options, session IDs or owner decisions through a Webview/browser.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import {realpath,stat} from 'node:fs/promises';
import path from 'node:path';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {ApplicationRequestSchema,FrameSchema,InboundMcpStatusSchema,InboundMcpEntrySchema,InboundMcpControlRequestSchema,
  ReviewInboundMcpControlSchema,InboundMcpOperation,InboundMcpState,type InboundMcpControlRequest,type ApplicationResponse,type Frame,type InboundMcpEntry,type InboundMcpStatus,type ReviewInboundMcpControl}
  from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {canonicalScope,encode,FrameDecoder,MAX_FRAME,RpcProblem,type Scope} from './rpc';

type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Reply=ApplicationResponse['result'];
const uuid=(v:string)=>/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const digest=(v:string)=>/^[0-9a-f]{64}$/.test(v);
const safe=(v:string,max:number)=>v.length>0&&v.length<=max&&!/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/.test(v);
function demand(ok:unknown,message:string):asserts ok{if(!ok)throw new RpcProblem(message)}
const same=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
const rowWire=(e:InboundMcpEntry)=>toBinary(InboundMcpEntrySchema,e);
export const sameInboundMcpEntry=(a:InboundMcpEntry,b:InboundMcpEntry)=>same(rowWire(a),rowWire(b));
const rowId=(v:string)=>v.startsWith('p:')?uuid(v.slice(2)):v.startsWith('g:')&&digest(v.slice(2));
const resource=(p:number)=>`http://127.0.0.1:${p}/mcp`;
const SESSION_MS=8*60*60*1000;

export interface ReviewedInboundMcpLaunch {
  readonly executable:string;readonly library:string;readonly store:string;readonly port:number;
  readonly executableStamp:string;readonly libraryStamp:string;readonly storeStamp:string;
}
async function stamp(file:string,kind:'file'|'directory'):Promise<string>{
  const v=await stat(file,{bigint:true});
  demand((kind==='file'?v.isFile():v.isDirectory())&&v.ino>0n,'Selected native object identity unavailable');
  return [v.dev,v.ino,...(kind==='file'?[v.size,v.mtimeNs,v.ctimeNs]:[])].map(String).join(':');
}
function disjoint(a:string,b:string){
  const within=(base:string,child:string)=>{const r=path.relative(base,child);return !r||(!path.isAbsolute(r)&&r!=='..'&&!r.startsWith('..'+path.sep))};
  return !within(a,b)&&!within(b,a);
}
export async function canonicalInboundMcpLaunch(scope:Scope,store:string,port:number):Promise<ReviewedInboundMcpLaunch>{
  demand(path.isAbsolute(store)&&safe(store,32768)&&Number.isInteger(port)&&port>=1024&&port<=65535,'Select a local authorization directory and unprivileged port');
  const local=await canonicalScope({executable:scope.executable,library:scope.library});
  const exactStore=await realpath(store);
  demand(disjoint(local.library,exactStore),'Authorization directory must be separate from library');
  const [executableStamp,libraryStamp,storeStamp]=await Promise.all([stamp(local.executable,'file'),stamp(local.library,'directory'),stamp(exactStore,'directory')]);
  return Object.freeze({executable:local.executable,library:local.library,store:exactStore,port,executableStamp,libraryStamp,storeStamp});
}
async function verifyLaunch(approved:ReviewedInboundMcpLaunch){
  const exact=await canonicalInboundMcpLaunch({executable:approved.executable,library:approved.library},approved.store,approved.port);
  demand(Object.keys(exact).every(k=>exact[k as keyof ReviewedInboundMcpLaunch]===approved[k as keyof ReviewedInboundMcpLaunch]),'Reviewed inbound MCP startup changed');
  return exact;
}
function redirectValid(v:string){
  try{const u=new URL(v);return safe(v,2048)&&u.href===v&&u.protocol==='http:'&&(/^127(?:\.\d{1,3}){3}$/.test(u.hostname)||u.hostname==='[::1]')&&!!u.port&&!u.username&&!u.password&&!u.hash&&!u.search}catch{return false}
}
// Exact requested capabilities only. No provider-selected unknown or write
// scopes are admitted even if the daemon makes a forged pending projection.
function checkEntry(e:InboundMcpEntry){
  demand(rowId(e.id)&&e.value.case!==undefined,'Invalid inbound MCP entry');
  const v=e.value.value;
  demand(safe(v.clientName,200)&&digest(v.clientRegistrationSha256)&&safe(v.scope,60000)&&v.collections.length<=32,'Invalid MCP registration or scope');
  const keys=new Set<string>();
  for(const c of v.collections){
    demand(safe(c.membershipKey,1024)&&!keys.has(c.membershipKey)&&
      (c.nativeId===undefined||safe(c.nativeId,64))&&(c.displayPath===undefined||safe(c.displayPath,16000))&&
      ['legacy_literal','active','unavailable','missing_or_deleted','invalid_key'].includes(c.status),'Invalid MCP collection projection');
    keys.add(c.membershipKey);
  }
  if(e.value.case==='grant'){
    demand(e.id.startsWith('g:')&&e.value.value.expiresUnixSeconds>=0n&&e.value.value.expiresUnixSeconds<=253402300799n,'Invalid recorded grant');
    return;
  }
  const p=e.value.value, parts=p.scope.split(' ');
  demand(e.id.startsWith('p:')&&parts.length<=32&&new Set(parts).size===parts.length&&redirectValid(p.redirectUri)&&p.approvedItems<=100000n&&
    p.grantExpiresInSeconds>0n&&p.grantExpiresInSeconds<=604800n,'Invalid pending OAuth review');
  const scoped=new Set<string>();
  for(const part of parts){
    if(['library:read','attachment:read','offline_access'].includes(part))continue;
    demand(/^collection:read:[A-Za-z0-9_-]+$/.test(part),'Unsupported permission requested');
    const raw=part.slice('collection:read:'.length),bytes=Buffer.from(raw,'base64url');
    demand(bytes.toString('base64url')===raw,'Invalid collection scope coding');
    const key=new TextDecoder('utf-8',{fatal:true}).decode(bytes);
    demand(keys.has(key)&&!scoped.has(key),'Scope lacks matching reviewed collection');scoped.add(key);
  }
  const all=parts.includes('library:read');
  demand(scoped.size===keys.size&&(all?scoped.size===0:scoped.size>0)&&p.refreshAllowed===parts.includes('offline_access')&&p.attachmentReadAllowed===parts.includes('attachment:read'),'MCP request scope mismatch');
}

function checkStatus(v:InboundMcpStatus,session:string,expectedResource:string,after:string,limit:number){
  demand(v.ownerSession===session&&uuid(v.viewId)&&v.resource===expectedResource&&[InboundMcpState.STOPPED,InboundMcpState.STARTING,InboundMcpState.RUNNING,InboundMcpState.FAILED].includes(v.state)
    &&v.pendingCount<=16&&v.grantCount<=384&&v.entries.length<=limit,'Invalid inbound MCP status');
  let last=after;
  for(const e of v.entries){checkEntry(e);demand(e.id>last,'MCP cursor repeated or unordered');last=e.id;}
  demand(!v.nextAfterId||v.entries.length>0&&v.nextAfterId===last,'Invalid inbound MCP paging');
  demand(v.entries.filter(r=>r.value.case==='pending').length<=v.pendingCount&&v.entries.filter(r=>r.value.case==='grant').length<=v.grantCount&&
    (v.state===InboundMcpState.RUNNING||(!v.pendingCount&&!v.grantCount&&!v.entries.length)),'MCP status and entries differ');
}
export interface NativeInboundMcpReview {
  readonly operation:InboundMcpOperation;readonly resource:string;readonly entry?:InboundMcpEntry;
}
export type NativeMcpConfirm=(review:NativeInboundMcpReview)=>Promise<boolean>;
type Pending={id:bigint;method:Method;timer:NodeJS.Timeout;resolve:(r:Reply)=>void;reject:(e:Error)=>void;reviewSeen:boolean;confirmed?:boolean};
export class NativeInboundMcpClient {
  private current?:Pending;
  private session?:string;
  private next=1n;
  private hostId=0n;
  private nonces=new Set<string>();
  private issued?:{view:InboundMcpStatus;bytes:Uint8Array};
  private witness?:{request:InboundMcpControlRequest;entryWire?:Uint8Array;confirm:NativeMcpConfirm};
  private closed=false;
  private exiting:Promise<void>;
  private closing?:Promise<void>;
  private lifetime:NodeJS.Timeout;
  private closeCallback?:()=>void;
  private constructor(private child:ChildProcessWithoutNullStreams,private readonly expectedResource:string,private timeout:number){
    this.exiting=new Promise(resolve=>child.once('close',()=>resolve()));
    this.lifetime=setTimeout(()=>this.fail(new RpcProblem('Native MCP owner session expired')),SESSION_MS);
    const decoder=new FrameDecoder(frame=>this.receive(frame));
    child.stdout.on('data',(chunk:Buffer)=>{if(!this.closed)try{decoder.feed(chunk)}catch{this.fail(new RpcProblem('Invalid native MCP owner frame'))}});
    child.stdout.once('end',()=>{if(!this.closed)this.fail(new RpcProblem('Native MCP owner disconnected'))});
    child.stderr.resume(); // no private detail/token/paths logged
    child.once('error',()=>this.fail(new RpcProblem('Native MCP owner unavailable')));
    child.stdin.on('error',()=>this.fail(new RpcProblem('Native MCP owner transport failed')));
    child.once('close',()=>this.fail(new RpcProblem('Native MCP owner process exited')));
  }
  static async connect(approved:ReviewedInboundMcpLaunch,signal?:AbortSignal,timeout=120000):Promise<NativeInboundMcpClient>{
    demand(Number.isInteger(timeout)&&timeout>=100&&timeout<=180000&&!signal?.aborted,'Invalid or canceled native MCP startup');
    const exact=await verifyLaunch(approved);demand(!signal?.aborted,'Native MCP startup canceled');
    const env:NodeJS.ProcessEnv={};for(const key of ['SystemRoot','WINDIR','TEMP','TMP','LANG','LC_ALL'])if(process.env[key]!==undefined)env[key]=process.env[key];
    const child=spawn(exact.executable,['--library',exact.library,'--inbound-mcp-owner-store',exact.store,'--inbound-mcp-owner-port',String(exact.port)],{cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
    const client=new NativeInboundMcpClient(child,resource(exact.port),timeout);
    const abort=()=>void client.dispose();signal?.addEventListener('abort',abort,{once:true});
    try{
      const reply=await client.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode-native-inbound-mcp',host:{inboundMcpReview:true}}});
      demand(reply.case==='capabilities','Native MCP owner capability missing');
      const v=reply.value;
      demand(v.protocolVersion===1&&!v.nativeResidentOriginalSelection&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeOwnerRulesRead&&!v.nativeTaskReplacement&&!v.nativeResearchOwner&&!v.nativeResearchSession&&v.libraryRead&&!v.mutation&&!v.researchRead&&!v.ownerSession&&!v.committedEventPoll&&!v.metadataRecovery&&
        !v.eventSubscription&&!v.workspaceBridge&&!v.agentRuntimeBridge&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchProgress&&!v.researchProgressEvents&&!v.researchCoordinatorProgress&&!v.researchCoordinatorHistory&&!v.researchTaskHistory&&
        !v.syntheticAgentRuntime&&!v.syntheticAgentSession&&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.agentSettingsOwner&&!v.agentSettingsSession&&!v.agentRoleReview&&v.inboundMcpOwner&&uuid(v.inboundMcpSession)&&v.maxFrameBytes===MAX_FRAME&&v.maxPage===64&&!signal?.aborted,
        'Native MCP owner capability differs from reviewed startup');
      client.session=v.inboundMcpSession;return client;
    }catch(e){await client.dispose();throw e}finally{signal?.removeEventListener('abort',abort)}
  }
  get isClosed(){return this.closed}
  onClose(callback:()=>void){this.closeCallback=callback;if(this.closed)callback()}
  async status(after='',limit=16):Promise<InboundMcpStatus>{
    demand(this.session&&!this.closed&&!this.current&&(after===''||after==='p:'||rowId(after))&&Number.isInteger(limit)&&limit>=1&&limit<=16,'Invalid or busy native MCP status');
    this.issued=undefined;
    try{
      const reply=await this.exchange({case:'inboundMcpStatus',value:{ownerSession:this.session,afterId:after,limit}});
      demand(reply.case==='inboundMcpStatus','Expected actual native MCP status');
      checkStatus(reply.value,this.session,this.expectedResource,after,limit);
      this.issued={view:reply.value,bytes:toBinary(InboundMcpStatusSchema,reply.value)};return reply.value;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
  }
  async control(view:InboundMcpStatus,operation:InboundMcpOperation,targetId:string,confirm:NativeMcpConfirm):Promise<boolean>{
    demand(!this.closed&&this.session&&!this.current&&this.issued?.view===view&&same(this.issued.bytes,toBinary(InboundMcpStatusSchema,view)),'Native MCP view stale or busy');
    const entry=view.entries.find(e=>e.id===targetId);
    demand(
      operation===InboundMcpOperation.START&&targetId===''&&[InboundMcpState.STOPPED,InboundMcpState.FAILED].includes(view.state)||
      operation===InboundMcpOperation.STOP&&targetId===''&&[InboundMcpState.STARTING,InboundMcpState.RUNNING].includes(view.state)||
      [InboundMcpOperation.APPROVE,InboundMcpOperation.DENY].includes(operation)&&entry?.value.case==='pending'||
      operation===InboundMcpOperation.REVOKE&&entry?.value.case==='grant'&&!entry.value.value.revoked,
      'Unreviewable inbound MCP operation');
    const request=create(InboundMcpControlRequestSchema,{ownerSession:this.session,viewId:view.viewId,operation,targetId});
    this.issued=undefined;this.witness={request,entryWire:entry?rowWire(entry):undefined,confirm};
    try{
      const reply=await this.exchange({case:'inboundMcpControl',value:request});
      demand(reply.case==='inboundMcpControlResult','Native MCP accepted result missing');
      return reply.value.accepted;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}
    finally{this.witness=undefined}
  }
  private exchange(method:Method):Promise<Reply>{
    demand(!this.closed&&!this.current&&this.next<=BigInt(Number.MAX_SAFE_INTEGER),'Native MCP owner closed or busy');
    const id=this.next++;
    return new Promise<Reply>((resolve,reject)=>{
      const timer=setTimeout(()=>this.fail(new RpcProblem('Native MCP owner deadline exceeded')),this.timeout);
      this.current={id,method,timer,resolve,reject,reviewSeen:false};
      try{this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}})}catch{this.fail(new RpcProblem('Native MCP owner write failed'))}
    }).then(r=>{if(r.case==='error')throw new RpcProblem('Native MCP owner request rejected',r.value.code);return r});
  }
  private write(frame:MessageInitShape<typeof FrameSchema>){
    demand(!this.closed&&this.child.stdin.writable,'Native MCP owner closed');
    this.child.stdin.write(encode(frame),e=>{if(e)this.fail(new RpcProblem('Native MCP owner write failed'))});
  }
  private receive(frame:Frame){
    const p=this.current;demand(p&&!this.closed,'Unexpected native MCP message');
    if(frame.direction.case==='hostRequest'){
      const h=frame.direction.value,w=this.witness;
      demand(h.requestId===this.hostId+1n&&!p.reviewSeen&&p.method.case==='inboundMcpControl'&&w&&h.method.case==='reviewInboundMcpControl','Unexpected native MCP reverse review');
      const r=h.method.value;
      demand(uuid(r.reviewId)&&!this.nonces.has(r.reviewId)&&this.nonces.size<4096&&r.resource===this.expectedResource&&r.requested&&
        same(toBinary(InboundMcpControlRequestSchema,r.requested),toBinary(InboundMcpControlRequestSchema,w.request))&&
        (w.entryWire?r.entry&&same(rowWire(r.entry),w.entryWire):!r.entry),'Native MCP reverse review differs from exact view');
      p.reviewSeen=true;this.hostId=h.requestId;this.nonces.add(r.reviewId);
      void this.review(p,h.requestId,r,w.confirm);return;
    }
    demand(frame.direction.case==='applicationResponse','Unexpected native MCP direction');
    const r=frame.direction.value;demand(r.requestId===p.id&&r.result.case!==undefined,'Mismatched native MCP result');
    if(r.result.case==='inboundMcpControlResult')demand(p.method.case==='inboundMcpControl'&&p.reviewSeen&&p.confirmed!==undefined&&(!r.result.value.accepted||p.confirmed),'Native MCP result lacks native consent');
    this.current=undefined;clearTimeout(p.timer);p.resolve(r.result);
  }
  private async review(p:Pending,hostId:bigint,r:ReviewInboundMcpControl,confirm:NativeMcpConfirm){
    const exact=toBinary(ReviewInboundMcpControlSchema,r);
    let accepted=false;try{accepted=await confirm(Object.freeze({operation:r.requested!.operation,resource:r.resource,entry:r.entry}))===true}catch{}
    // Modal completion after timeout/close is always discarded, not replayed.
    if(this.closed||this.current!==p)return;
    if(!same(exact,toBinary(ReviewInboundMcpControlSchema,r))){this.fail(new RpcProblem("Native MCP review changed"));return;}
    p.confirmed=accepted;
    try{this.write({direction:{case:'hostResponse',value:{requestId:hostId,result:{case:'inboundMcpControlDecision',value:{reviewed:r,confirmed:accepted}}}}})}catch{this.fail(new RpcProblem('Native MCP owner decision could not be delivered'))}
  }
  private fail(error:Error){
    if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(error)}
    void this.dispose();
  }
  dispose():Promise<void>{
    if(this.closing)return this.closing;
    this.closed=true;this.session=undefined;this.issued=undefined;this.witness=undefined;this.nonces.clear();clearTimeout(this.lifetime);
    if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Native MCP owner closed'))}
    // EOF lets the daemon deny pending callbacks and close its listener. A
    // hung child gets bounded termination; never leave a managed listener.
    this.child.stdin.end();
    const term=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill()},1500);
    const kill=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL')},3500);
    this.closing=this.exiting.finally(()=>{clearTimeout(term);clearTimeout(kill);this.closeCallback?.()});
    return this.closing;
  }
}
