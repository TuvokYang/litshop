import {projectNativeOwnerRules} from './native_owner_rules_model';
import {NativeOwnerRuleLevel,NativeOwnerRuleScopeSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
// Native extension-host transport only. Ordinary ApplicationClient, the
// browser preview and the progress webview remain unable to initialize this
// authority. No shell, network listener, agent process or credential access.
import {spawn,type ChildProcessWithoutNullStreams} from 'node:child_process';
import {realpath,stat} from 'node:fs/promises';
import path from 'node:path';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {ApplicationRequestSchema,FrameSchema,ChangeAgentSettingsRoleSchema,AgentSettingsProfilesSchema,AgentSettingsRole,AgentSettingsTransport,AgentSettingsApprovalMode,AgentModelInformationSource,AgentModelPriceMeter,AgentModelReadTokenBasis,
  type AgentModelOverview as WireModelOverview,type Frame,type ApplicationResponse,type AgentSettingsProfiles,type AgentSettingsRoleResult,type ChangeAgentSettingsRole,type ReviewAgentSettingsRole} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {canonicalScope,encode,FrameDecoder,MAX_FRAME,RpcProblem,type Scope} from './rpc';
import {validAgentModelOverview,publicModelLabel,type AgentModelOverview,type ModelInformationSource,type ModelPriceMeter,type AgentProfileRow,type AgentRole,type PolicyMode,type ResourceRow,type SettingsSnapshot} from '../../../ui/webview/src/agent-settings-contract';
type Method=NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Response=ApplicationResponse['result'];
export interface ReviewedAgentSettingsLaunch {executable:string;library:string;configRoot:string;roleWrites:boolean}
export interface NativeRoleReviewHost {confirm:(review:Readonly<{profileName:string;role:AgentRole;previous:boolean;enabled:boolean}>)=>Promise<boolean>}
export async function canonicalAgentSettingsLaunch(scope:Scope,configRoot:string,roleWrites:boolean):Promise<ReviewedAgentSettingsLaunch>{
  demand(path.isAbsolute(configRoot)&&!/[\u0000-\u001f\u007f]/.test(configRoot)&&typeof roleWrites==='boolean','Choose a local configuration directory');
  const readOnly=await canonicalScope({executable:scope.executable,library:scope.library});
  const root=await realpath(configRoot);demand((await stat(root)).isDirectory(),'Configuration directory unavailable');
  return {executable:readOnly.executable,library:readOnly.library,configRoot:root,roleWrites};
}
function demand(ok:unknown,message:string):asserts ok{if(!ok)throw new RpcProblem(message)}
const uuid=(s:string)=>/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(s);
const safe=(s:string,cap:number)=>s.trim().length>0&&s.length<=cap&&!/[\u0000-\u001f\u007f]/.test(s);
const roleWire:Record<AgentRole,AgentSettingsRole>={coordinator:AgentSettingsRole.COORDINATOR,executor:AgentSettingsRole.EXECUTOR,verifier:AgentSettingsRole.VERIFIER,writer:AgentSettingsRole.WRITER,reviewer:AgentSettingsRole.REVIEWER,translator:AgentSettingsRole.TRANSLATOR,assistant:AgentSettingsRole.ASSISTANT,researcher:AgentSettingsRole.RESEARCHER};
const roleFromWire=(role:AgentSettingsRole)=>Object.entries(roleWire).find(([,v])=>v===role)?.[0] as AgentRole|undefined;
const modeFromWire=(v:AgentSettingsApprovalMode):PolicyMode|undefined=>v===AgentSettingsApprovalMode.MANUAL?'manual':v===AgentSettingsApprovalMode.SCOPED_AUTO?'scoped_auto':v===AgentSettingsApprovalMode.REVIEWER?'reviewer':undefined;
const transportFromWire=(v:AgentSettingsTransport)=>v===AgentSettingsTransport.NATIVE?'native':v===AgentSettingsTransport.XML?'xml':v===AgentSettingsTransport.BOTH?'both':undefined;
const wireEqual=(a:ChangeAgentSettingsRole,b:ChangeAgentSettingsRole)=>Buffer.from(toBinary(ChangeAgentSettingsRoleSchema,a)).equals(Buffer.from(toBinary(ChangeAgentSettingsRoleSchema,b)));
const one=<T extends string>(value:string,choices:readonly T[]):value is T=>(choices as readonly string[]).includes(value);
const publicThinking=(value:string)=>one(value,['none','off','minimal','low','medium','high','xhigh','max','auto','default','extra-high'] as const);
const modelSource=(v:AgentModelInformationSource|undefined):ModelInformationSource|undefined=>{
  if(v===undefined)return undefined;
  switch(v){case AgentModelInformationSource.ACP:return 'acp';case AgentModelInformationSource.CATALOG_REFERENCE:return 'catalog_reference';case AgentModelInformationSource.ACP_WITH_CATALOG_REFERENCE:return 'acp_with_catalog_reference';default:throw new RpcProblem('Invalid model information source')}
};
const modelMeter=(v:AgentModelPriceMeter):ModelPriceMeter=>{
  switch(v){case AgentModelPriceMeter.INPUT:return 'input';case AgentModelPriceMeter.OUTPUT:return 'output';case AgentModelPriceMeter.CACHE_READ:return 'cache_read';case AgentModelPriceMeter.CACHE_WRITE:return 'cache_write';default:throw new RpcProblem('Invalid price meter')}
};
const readBasis=(v:AgentModelReadTokenBasis|undefined):'fresh'|'inclusive'|undefined=>{
  if(v===undefined)return undefined;
  switch(v){case AgentModelReadTokenBasis.FRESH:return 'fresh';case AgentModelReadTokenBasis.INCLUSIVE:return 'inclusive';default:throw new RpcProblem('Invalid read token basis')}
};
const numericModelValue=(v:bigint|undefined):number|undefined=>{
  if(v===undefined)return undefined;demand(v>=0n&&v<=BigInt(Number.MAX_SAFE_INTEGER),'Invalid model numeric value');return Number(v);
};
function projectModelPrice(p:WireModelOverview['priceInfo'][number]){
 return {meter:modelMeter(p.meter),rateMicrosPerMillionTokens:numericModelValue(p.rateMicrosPerMillionTokens),currency:p.currency,readBasis:readBasis(p.readBasis),
   contextMinTokens:numericModelValue(p.contextMinTokens),contextMaxTokensExclusive:numericModelValue(p.contextMaxTokensExclusive),timeStartMinute:p.timeStartMinute,timeEndMinute:p.timeEndMinute,weekdayMask:p.weekdayMask,timezone:p.timezone,source:modelSource(p.source)};
}
function projectLongDecode(v:WireModelOverview['catalogLongDecode']){
 return v&&{defaultMaxOutputTokens:numericModelValue(v.defaultMaxOutputTokens),conditionalMaxOutputTokens:numericModelValue(v.conditionalMaxOutputTokens),sharedContextTokens:numericModelValue(v.sharedContextTokens)};
}
function projectModelOverview(o:WireModelOverview):AgentModelOverview{
  const value={model:o.model,contextWindow:numericModelValue(o.contextWindow),contextSource:modelSource(o.contextSource),
    maxInputTokens:numericModelValue(o.maxInputTokens),maxInputSource:modelSource(o.maxInputSource),
    maxOutputTokens:numericModelValue(o.maxOutputTokens),maxOutputSource:modelSource(o.maxOutputSource),source:modelSource(o.source),
    capabilities:Object.fromEntries(Object.entries(o.capabilities)),capabilitySource:modelSource(o.capabilitySource),
    acpPromptCapabilities:o.acpPromptCapabilities&&{text:o.acpPromptCapabilities.text,image:o.acpPromptCapabilities.image,audio:o.acpPromptCapabilities.audio,embeddedContext:o.acpPromptCapabilities.embeddedContext},
    offerId:o.offerId&&{providerId:o.offerId.providerId,apiModelId:o.offerId.apiModelId},
    priceInfo:o.priceInfo.map(projectModelPrice),catalogLongDecode:projectLongDecode(o.catalogLongDecode),
    catalogReference:o.catalogReference&&{modelVendor:o.catalogReference.modelVendor,modelName:o.catalogReference.modelName,ambiguous:o.catalogReference.ambiguous,truncated:o.catalogReference.truncated,
      offers:o.catalogReference.offers.map(v=>({providerId:v.providerId,providerName:v.providerName,publicBaseUrl:v.publicBaseUrl,apiModelId:v.apiModelId,
        contextWindow:numericModelValue(v.contextWindow),maxInputTokens:numericModelValue(v.maxInputTokens),maxOutputTokens:numericModelValue(v.maxOutputTokens),
        capabilityOverrides:Object.fromEntries(Object.entries(v.capabilityOverrides)),priceInfo:v.priceInfo.map(projectModelPrice),pricesTruncated:v.pricesTruncated,catalogLongDecode:projectLongDecode(v.catalogLongDecode)}))}};
  demand(validAgentModelOverview(value),'Invalid exact model overview');return value;
}
export function settingsProjection(value:AgentSettingsProfiles,session:string,canReview:boolean,revision:number,locale:'zh-CN'|'en-US'):SettingsSnapshot{
  demand(value.settingsSession===session&&uuid(session)&&uuid(value.viewId)&&value.roleReviewAvailable===canReview&&value.profiles.length<=64&&Number.isSafeInteger(revision)&&revision>0,'Invalid native settings scope');
  const ids=new Set<string>(),profiles:AgentProfileRow[]=[];
  for(const p of value.profiles){
    demand(/^[A-Za-z0-9_-]{1,64}$/.test(p.id)&&!ids.has(p.id)&&p.revision>0n&&p.revision<=BigInt(Number.MAX_SAFE_INTEGER)&&safe(p.name,256)&&p.roles.length<=8&&new Set(p.roles).size===p.roles.length&&p.roles.every(r=>roleFromWire(r)),'Invalid actual agent profile');
    ids.add(p.id);
    const transport=transportFromWire(p.transport),edit=modeFromWire(p.edit),del=modeFromWire(p.delete),execute=modeFromWire(p.execute),external=modeFromWire(p.external);
    demand(transport&&edit&&del&&execute&&external&&Number.isSafeInteger(p.toolCount)&&p.toolCount>=0&&p.toolCount<=64&&(p.contextBudget===undefined||Number.isSafeInteger(p.contextBudget)&&p.contextBudget>0)&&(p.declaredProvider===undefined||['codex','antigravity','gemini','opencode'].includes(p.declaredProvider)),'Invalid actual agent settings');
    demand((p.model===undefined||p.modelConfigured===true&&publicModelLabel(p.model))&&(p.thinking===undefined||p.thinkingConfigured===true&&publicThinking(p.thinking)),'Invalid saved model display metadata');
    const c=p.connection,pr=p.prompt,n=p.network;
    demand(!c||(one(c.kind,['managed','custom'] as const)&&one(c.workingDirectory,['temporary','configured'] as const)&&Number.isSafeInteger(c.timeoutSeconds)&&c.timeoutSeconds>=1&&c.timeoutSeconds<=3600&&Number.isSafeInteger(c.environmentRefCount)&&c.environmentRefCount>=0&&c.environmentRefCount<=32),'Invalid connection summary');
    demand(!pr||one(pr.template,['none','deep_read','review','evidence','methods','gaps','verify','synthesis','reproduce'] as const),'Invalid prompt summary');
    demand(!n||(one(n.mode,['direct','system','explicit'] as const)&&one(n.source,['profile','agent_default','application_default','default'] as const)),'Invalid network summary');
    const connection=c&&one(c.kind,['managed','custom'] as const)&&one(c.workingDirectory,['temporary','configured'] as const)?{
      kind:c.kind,timeoutSeconds:c.timeoutSeconds,workingDirectory:c.workingDirectory,environmentRefCount:c.environmentRefCount,
      persistentAuth:c.persistentAuth,requireOsIsolation:c.requireOsIsolation,osIsolationAvailable:c.osIsolationAvailable}:undefined;
    const prompt=pr&&one(pr.template,['none','deep_read','review','evidence','methods','gaps','verify','synthesis','reproduce'] as const)?{template:pr.template,customConfigured:pr.customConfigured}:undefined;
    const network=n&&one(n.mode,['direct','system','explicit'] as const)&&one(n.source,['profile','agent_default','application_default','default'] as const)?{mode:n.mode,source:n.source}:undefined;
    // Pick only the explicit approved display projection; never spread raw
    // protobuf objects, unknown fields, runtime paths or provider metadata.
    const details={modelConfigured:p.modelConfigured,thinkingConfigured:p.thinkingConfigured,connection,prompt,network,modelOverview:p.modelOverview?projectModelOverview(p.modelOverview):undefined};
    profiles.push({id:p.id,revision:Number(p.revision),name:p.name,enabled:p.enabled,roles:p.roles.map(r=>roleFromWire(r)!),provider:p.declaredProvider,contextBudget:p.contextBudget,model:p.model,thinking:p.thinking,transport,toolCount:p.toolCount,policies:{edit,delete:del,execute,external},...details});
  }
  demand(value.globalResources.length<=16&&(value.globalResourcesAvailable||value.globalResources.length===0),'Invalid global resource summary');
  const resourceIds=new Set<string>();
  const resources:ResourceRow[]=value.globalResources.map(r=>{
    demand(one(r.module,['skills','workflows'] as const)&&new RegExp('^builtin/'+r.module+'/[a-z][a-z0-9-]{0,63}$').test(r.id)&&safe(r.name,256)&&!resourceIds.has(r.id),'Invalid packaged global resource');
    resourceIds.add(r.id);
    return {id:r.id.replaceAll('/','.'),name:r.name,revision,level:'global',module:r.module,selected:r.selected,effective:r.selected,editable:false};
  });
  return {version:1,viewId:value.viewId,revision,locale,profiles,resources:value.globalResourcesAvailable?resources:undefined,capabilities:{editRoles:canReview,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:false,editProfile:false,deleteProfile:false}};
}
type Pending={id:bigint;method:Method;timer:NodeJS.Timeout;resolve:(r:Response)=>void;reject:(e:Error)=>void;reviewSeen:boolean;roleApproved?:boolean};
export class NativeAgentSettingsClient{
  private child:ChildProcessWithoutNullStreams;
  private current?:Pending;
  private nextId=1n;
  private lastHost=0n;
  private closed=false;
  private exiting:Promise<void>;
  private closing?:Promise<void>;
  private settingsSession?:string;
  private rulesReadable=false;
  private issued?:{view:AgentSettingsProfiles;wire:Uint8Array};
  private callback?:()=>void;
  private constructor(child:ChildProcessWithoutNullStreams,private readonly owner:NativeRoleReviewHost,private readonly allowRoleWrites:boolean,private readonly timeout:number){
    this.child=child;this.exiting=new Promise(resolve=>child.once('close',()=>resolve()));
    const decoder=new FrameDecoder(frame=>this.receive(frame));
    child.stdout.on('data',(chunk:Buffer)=>{if(!this.closed)try{decoder.feed(chunk)}catch{this.fail(new RpcProblem('Invalid owner settings RPC frame'))}});
    child.stdout.once('end',()=>{if(!this.closed)this.fail(new RpcProblem('Owner settings daemon disconnected'))});
    child.stderr.resume();
    child.once('error',()=>this.fail(new RpcProblem('Could not open owner settings daemon')));
    child.stdin.on('error',()=>this.fail(new RpcProblem('Owner settings write failed')));
    child.once('close',()=>this.fail(new RpcProblem('Owner settings daemon exited')));
  }
  static async connect(approved:ReviewedAgentSettingsLaunch,owner:NativeRoleReviewHost,signal?:AbortSignal,timeout=60000):Promise<NativeAgentSettingsClient>{
    demand(Number.isFinite(timeout)&&timeout>=100&&timeout<=120000&&!signal?.aborted,'Invalid or canceled settings connection');
    const exact=await canonicalAgentSettingsLaunch({executable:approved.executable,library:approved.library},approved.configRoot,approved.roleWrites);
    demand(exact.executable===approved.executable&&exact.library===approved.library&&exact.configRoot===approved.configRoot&&exact.roleWrites===approved.roleWrites&&!signal?.aborted,'Reviewed settings scope changed');
    const argv=['--library',exact.library,'--agent-settings-root',exact.configRoot];
    if(exact.roleWrites)argv.push('--agent-role-writes','allow');
    const env:NodeJS.ProcessEnv={};
    for(const key of ['SystemRoot','WINDIR','TEMP','TMP','LANG','LC_ALL'])if(process.env[key]!==undefined)env[key]=process.env[key];
    const child=spawn(exact.executable,argv,{cwd:path.dirname(exact.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
    const c=new NativeAgentSettingsClient(child,owner,exact.roleWrites,timeout);
    const abort=()=>void c.dispose();signal?.addEventListener('abort',abort,{once:true});
    try{
      const r=await c.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode-owner-settings',host:{agentSettingsOwner:true,agentRoleReview:exact.roleWrites,nativeOwnerRulesRead:true}}});
      demand(r.case==='capabilities','Expected settings capability');
      const v=r.value;
      demand(v.protocolVersion===1&&!v.nativeResidentOriginalSelection&&!v.nativeResidentVerification&&!v.nativeGraphControl&&!v.nativeTaskReplacement&&!v.nativeResearchOwner&&!v.nativeResearchSession&&v.libraryRead&&!v.researchRead&&!v.mutation&&!v.ownerSession&&!v.committedEventPoll&&!v.metadataRecovery&&!v.eventSubscription&&!v.workspaceBridge&&!v.agentRuntimeBridge&&!v.researchHandoffHistory&&!v.researchEvidence&&!v.researchBoardSignals&&!v.researchProgress&&!v.researchProgressEvents&&v.maxFrameBytes===MAX_FRAME&&v.maxPage===64&&!v.syntheticAgentRuntime&&!v.syntheticAgentSession&&!v.nativeIndependentAgentOwner&&!v.nativeIndependentAgentSession&&!v.nativeIndependentAgentAuth&&!v.inboundMcpOwner&&!v.inboundMcpSession&&v.agentSettingsOwner&&uuid(v.agentSettingsSession)&&v.agentRoleReview===exact.roleWrites&&!signal?.aborted,'Owner settings capability differs from reviewed startup');
      c.settingsSession=v.agentSettingsSession;c.rulesReadable=v.nativeOwnerRulesRead;return c;
    }catch(e){await c.dispose();throw e;}finally{signal?.removeEventListener('abort',abort)}
  }
  get isClosed(){return this.closed}
  get canReview(){return !this.closed&&!!this.settingsSession&&this.allowRoleWrites}
  onClose(callback:()=>void){this.callback=callback;if(this.closed)callback()}
  private hold(view:AgentSettingsProfiles){
    settingsProjection(view,this.settingsSession!,this.canReview,1,'en-US');
    this.issued={view,wire:toBinary(AgentSettingsProfilesSchema,view)};return view;
  }
  async list():Promise<AgentSettingsProfiles>{
    demand(!this.closed&&this.settingsSession&&!this.current,'Settings connection closed or busy');
    this.issued=undefined;
    try{
      const r=await this.exchange({case:'listAgentSettingsProfiles',value:{settingsSession:this.settingsSession}});
      demand(r.case==='agentSettingsProfiles','Expected actual settings catalog');return this.hold(r.value);
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}
  }
  /** Native local owner list only; does not disturb the exact role view. */
  async readOwnerRules(){
    if(!this.rulesReadable)return undefined;
    demand(!this.closed&&this.settingsSession&&!this.current,'Rules connection closed or busy');
    const scope=create(NativeOwnerRuleScopeSchema,{ownerSession:this.settingsSession,level:NativeOwnerRuleLevel.GLOBAL});
    try{
      const r=await this.exchange({case:'nativeOwnerRulesRead',value:{scope}});
      demand(r.case==='nativeOwnerRulesView','Expected saved owner Rules');
      return projectNativeOwnerRules(scope,r.value);
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e}

  }
  async changeRole(view:AgentSettingsProfiles,profileId:string,profileRevision:number,role:AgentRole,enabled:boolean):Promise<AgentSettingsRoleResult>{
    const issued=this.issued,p=view.profiles.find(row=>row.id===profileId);
    demand(this.canReview&&!this.current&&issued?.view===view&&Buffer.from(issued.wire).equals(Buffer.from(toBinary(AgentSettingsProfilesSchema,view)))&&p&&Number.isSafeInteger(profileRevision)&&p.revision===BigInt(profileRevision)&&Object.hasOwn(roleWire,role)&&typeof enabled==='boolean'&&p.roles.includes(roleWire[role])!==enabled,'Stale or unavailable owner role change');
    const request=create(ChangeAgentSettingsRoleSchema,{settingsSession:this.settingsSession!,viewId:view.viewId,profileId,expectedProfileRevision:BigInt(profileRevision),role:roleWire[role],enabled});
    // Keep an exact immutable witness for the reverse review. No retry on
    // ambiguous transport failure, and one issued view per native operation.
    this.issued=undefined;
    this.reviewedProfile={profile:p.name,request,previous:p.roles.includes(roleWire[role])};
    try{
      const r=await this.exchange({case:'changeAgentSettingsRole',value:request});
      demand(r.case==='agentSettingsRoleResult','Expected exact role result');
      const result=r.value;
      if(result.snapshot){
        this.hold(result.snapshot);
        if(result.applied)demand(result.snapshot.profiles.some(row=>row.id===profileId&&row.revision===BigInt(profileRevision)+1n&&row.roles.includes(roleWire[role])===enabled),'Role result does not match actual new profile revision');
      }
      return result;
    }catch(e){if(!(e instanceof RpcProblem&&e.code!==undefined))await this.dispose();throw e;}
    finally{this.reviewedProfile=undefined;}
  }
  private reviewedProfile?:{profile:string;previous:boolean;request:ChangeAgentSettingsRole};
  private exchange(method:Method):Promise<Response>{
    demand(!this.closed&&!this.current&&this.nextId<=BigInt(Number.MAX_SAFE_INTEGER),'Settings connection closed or busy');
    const id=this.nextId++;
    return new Promise<Response>((resolve,reject)=>{
      const timer=setTimeout(()=>this.fail(new RpcProblem('Owner settings deadline exceeded')),this.timeout);
      this.current={id,method,timer,resolve,reject,reviewSeen:false};
      try{this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}})}catch{this.fail(new RpcProblem('Owner settings RPC write failed'))}
    }).then(r=>{if(r.case==='error')throw new RpcProblem('Owner settings request rejected',r.value.code);return r});
  }
  private write(frame:MessageInitShape<typeof FrameSchema>){
    demand(!this.closed&&this.child.stdin.writable,'Settings RPC closed');
    this.child.stdin.write(encode(frame),e=>{if(e)this.fail(new RpcProblem('Owner settings RPC write failed'))});
  }
  private receive(frame:Frame){
    const pending=this.current;demand(pending&&!this.closed,'Unexpected settings RPC message');
    if(frame.direction.case==='hostRequest'){
      const host=frame.direction.value;
      demand(host.requestId===this.lastHost+1n&&!pending.reviewSeen&&pending.method.case==='changeAgentSettingsRole'&&this.canReview&&host.method.case==='reviewAgentSettingsRole','Unexpected native settings reverse request');
      this.lastHost=host.requestId;pending.reviewSeen=true;
      const review=host.method.value,witness=this.reviewedProfile;
      demand(witness&&uuid(review.reviewId)&&review.requested&&wireEqual(review.requested,witness.request)&&review.profileName===witness.profile&&review.oldEnabled===witness.previous&&review.oldEnabled!==review.requested.enabled,'Native role review does not match the exact held profile');
      void this.handleReview(pending,host.requestId,review,witness.request);
      return;
    }
    demand(frame.direction.case==='applicationResponse','Unexpected settings RPC direction');
    const response=frame.direction.value;
    demand(response.requestId===pending.id&&response.result.case!==undefined,'Mismatched settings response');
    if(response.result.case==='agentSettingsRoleResult')demand(pending.method.case==='changeAgentSettingsRole'&&pending.reviewSeen&&pending.roleApproved!==undefined&&(!response.result.value.applied||pending.roleApproved===true),'Mutation result lacks exact native owner review');
    this.current=undefined;clearTimeout(pending.timer);pending.resolve(response.result);
  }
  private async handleReview(pending:Pending,hostId:bigint,review:ReviewAgentSettingsRole,request:ChangeAgentSettingsRole){
    let approved=false;
    try{const role=roleFromWire(request.role);demand(role,'Unknown role');approved=await this.owner.confirm(Object.freeze({profileName:review.profileName,role,previous:review.oldEnabled,enabled:request.enabled}))===true}catch{}
    // The native modal may finish after timeout/cancellation or panel close.
    // Never send even a valid-looking approval to a replaced request.
    if(this.closed||this.current!==pending)return;
    pending.roleApproved=approved;
    try{this.write({direction:{case:'hostResponse',value:{requestId:hostId,result:{case:'agentSettingsRoleDecision',value:{reviewId:review.reviewId,requested:request,approved}}}}})}catch{this.fail(new RpcProblem('Native owner decision could not be delivered'))}
  }
  private fail(e:Error){
    if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(e)}
    void this.dispose();
  }
  dispose():Promise<void>{
    if(this.closing)return this.closing;
    this.closed=true;this.settingsSession=undefined;this.issued=undefined;this.reviewedProfile=undefined;
    if(this.current){const p=this.current;this.current=undefined;clearTimeout(p.timer);p.reject(new RpcProblem('Owner settings disconnected'))}
    this.child.stdin.end();
    if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill();
    const timer=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL')},1500);
    this.closing=this.exiting.finally(()=>{clearTimeout(timer);this.callback?.()});
    return this.closing;
  }
}
