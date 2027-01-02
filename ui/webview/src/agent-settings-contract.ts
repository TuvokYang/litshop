// Standalone owner settings channel. Not a ResearchSnapshot extension and not
// an authorization grant. Only a trusted local host can supply the capability;
// the ordinary HTTP progress browser must not create or forward this channel.
const originalResearchRoles=['coordinator','executor','verifier','writer','reviewer'] as const;
export const researchAgentRoles=[...originalResearchRoles,'researcher'] as const;
export type ResearchAgentRole=typeof researchAgentRoles[number];
// Reader capabilities belong to profile eligibility only, not research DAGs.
export const agentRoles=[...originalResearchRoles,'translator','assistant','researcher'] as const;
export type AgentRole=typeof agentRoles[number];
export const policyOperations=['read','edit','delete','execute','external','network'] as const;
export type PolicyOperation=typeof policyOperations[number];
export const policyModes=['manual','scoped_auto','reviewer'] as const;
export type PolicyMode=typeof policyModes[number];
export const settingsModules=['models','mcp','skills','workflows','rules'] as const;
export type SettingsModule=typeof settingsModules[number];
export type ResourceModule=Exclude<SettingsModule,'models'>;
export type ResourceLevel='global'|'workspace'|'task';
export interface ScopeIdentity {projectId:string;generation:number;workspaceId?:string;taskId?:string;taskRevision?:number}
export interface ProfileConnection {kind:'managed'|'custom';timeoutSeconds:number;workingDirectory:'temporary'|'configured';environmentRefCount:number;persistentAuth:boolean;requireOsIsolation:boolean;osIsolationAvailable:boolean}
export interface ProfilePrompt {template:'none'|'deep_read'|'review'|'evidence'|'methods'|'gaps'|'verify'|'synthesis'|'reproduce';customConfigured:boolean}
export interface ProfileNetwork {mode:'direct'|'system'|'explicit';source:'profile'|'agent_default'|'application_default'|'default'}
export const modelCapabilityKeys=['text_input','text_output','image_input','image_output','audio_input','audio_output','video_input','pdf_input','tool_calling','structured_output','reasoning','prompt_cache','streaming','web_fetch','web_search','asr','tts','code_execution','realtime','parallel_tool_calling','cache_read','cache_write','embedding','rerank','video_output','pdf_output'] as const;
export type ModelCapabilityKey=typeof modelCapabilityKeys[number];
export const modelInformationSources=['acp','catalog_reference','acp_with_catalog_reference'] as const;
export type ModelInformationSource=typeof modelInformationSources[number];
export const modelPriceMeters=['input','output','cache_read','cache_write'] as const;
export type ModelPriceMeter=typeof modelPriceMeters[number];
export interface ModelPriceInfo {
  meter:ModelPriceMeter;rateMicrosPerMillionTokens?:number;currency?:string;readBasis?:'fresh'|'inclusive';
  contextMinTokens?:number;contextMaxTokensExclusive?:number;timeStartMinute?:number;timeEndMinute?:number;weekdayMask?:number;
  timezone?:string;source:'catalog_reference';
}
/** Documented conditional catalog output mode, never an ACP grant. */
export interface ModelLongDecodeReference{defaultMaxOutputTokens:number;conditionalMaxOutputTokens:number;sharedContextTokens?:number}
export interface ModelCatalogOfferReference {
  providerId:string;providerName?:string;publicBaseUrl?:string;apiModelId:string;
  contextWindow?:number;maxInputTokens?:number;maxOutputTokens?:number;
  capabilityOverrides:Partial<Record<ModelCapabilityKey,boolean>>;priceInfo:ModelPriceInfo[];pricesTruncated:boolean;catalogLongDecode?:ModelLongDecodeReference;
}
export interface ModelCatalogReference {
  modelVendor?:string;modelName?:string;ambiguous:boolean;truncated:boolean;offers:ModelCatalogOfferReference[];
}
export interface AgentModelOverview {
  model?:string;contextWindow?:number;contextSource?:ModelInformationSource;
  maxInputTokens?:number;maxInputSource?:ModelInformationSource;maxOutputTokens?:number;maxOutputSource?:ModelInformationSource;
  source:ModelInformationSource;capabilities:Partial<Record<ModelCapabilityKey,boolean>>;capabilitySource?:ModelInformationSource;
  acpPromptCapabilities?:{text:boolean;image:boolean;audio:boolean;embeddedContext:boolean};
  offerId?:{providerId:string;apiModelId:string};priceInfo:ModelPriceInfo[];catalogReference?:ModelCatalogReference;catalogLongDecode?:ModelLongDecodeReference;
}
/** Public labels plus view-local ordinal; only dedicated native physical
 * settings owner may publish these from an exact Ready probe. */
export type ProfileProbeKind='model'|'thinking';
export interface ProfileProbeChoice{values:string[];selected:number;current:string}
export type ProfileProbeChoices=Partial<Record<ProfileProbeKind,ProfileProbeChoice>>;
export interface AgentProfileRow {
  id:string;revision:number;name:string;enabled:boolean;roles:AgentRole[];
  provider?:string;model?:string;thinking?:string;contextBudget?:number;
  modelConfigured?:boolean;thinkingConfigured?:boolean;modelOverview?:AgentModelOverview;
  probeChoices?:ProfileProbeChoices;probeStatus?:'ready'|'failed'|'closed';
  connection?:ProfileConnection;prompt?:ProfilePrompt;network?:ProfileNetwork;
  capabilities?:string[];transport?:'native'|'xml'|'both';toolCount?:number;
  // These are owner-configured preferences, not discovered provider capability.
  policies?:Partial<Record<Exclude<PolicyOperation,'read'|'network'>,PolicyMode>>;
}
// effective is configured availability at this scope; applied is an optional
// observation of the immutable current prompt snapshot. An unchecked row can
// still be applied until the host genuinely reassembles after compaction.
export interface ResourceRow {id:string;revision:number;name:string;level:ResourceLevel;module:ResourceModule;selected:boolean;effective:boolean;applied?:boolean;editable:boolean}
export interface WorkspacePolicyRow {operation:PolicyOperation;inside:boolean;outside:boolean;insideEditable:boolean;outsideEditable:boolean;effectiveInside?:boolean;effectiveOutside?:boolean;reviewerAvailable?:boolean;mode?:PolicyMode;allowedModes?:PolicyMode[]}
export interface RoleBindingRow {id:string;revision:number;role:ResearchAgentRole;name:string;profileId:string;profileRevision?:number;preferred:boolean;available:boolean}
/** Saved owner Rules, read-only native projection. No scope UUID, owner
 * session, path, edit permission or active-prompt claim is shown to WebView. */
export interface OwnerRuleLayer {
  level:'global'|'research'|'task';savedRevision:string;title?:string;rules:string[];
}
export function validOwnerRuleText(v:unknown):v is string{
  return typeof v==='string'&&!!v.trim()&&new TextEncoder().encode(v).length<=1024&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v)&&!/\p{Cs}/u.test(v);
}
/** A saved outbound device preset is not connected, enabled, authorized or applied. */
export interface SavedMcpPreset {name:string;kind:'outbound';state:'saved'}
export type NativeMcpAction='edit'|'reconnect'|'delete'|'inspect'|'disconnect';
export type NativeMcpRow={alias:string;name:string}&({kind:'preset';status:'saved'}|{kind:'connection';status:'ready'|'busy'|'revoked'});
export interface NativeMcpPanel{presets:'available'|'unavailable';rows:NativeMcpRow[]}
export function nativeMcpAllows(row:NativeMcpRow,action:unknown):action is NativeMcpAction{
 return row.kind==='preset'?row.status==='saved'&&(action==='edit'||action==='reconnect'||action==='delete'):
  (row.status==='ready'||row.status==='busy'||row.status==='revoked')&&(action==='inspect'||action==='disconnect'&&row.status!=='busy');
}
export const addAgentPresets=['codex','antigravity','gemini','opencode','custom'] as const;
export type AddAgentPreset=typeof addAgentPresets[number];
export type AddAgentStatus='found'|'missing'|'scanning'|'unsupported'|'unavailable'|'manual';
export interface AddAgentChoice{preset:AddAgentPreset;status:AddAgentStatus}
export interface SettingsSnapshot {
  addAgentChoices?:AddAgentChoice[];
  nativeMcpManager?:true;
  nativeMcpPanel?:NativeMcpPanel;
  nativeGlobalBuiltin?:true;
  nativeGlobalRules?:true;
  mcpPresets?:SavedMcpPreset[];
  ownerRules?:OwnerRuleLayer[];
  version:1;viewId:string;revision:number;locale:'zh-CN'|'en-US';scope?:ScopeIdentity;
  profiles?:AgentProfileRow[];roleBindings?:RoleBindingRow[];
  resources?:ResourceRow[];workspacePolicy?:WorkspacePolicyRow[];
  // Capability booleans only describe which *review requests* the Local host
  // can handle. Their presence is not permission to execute an operation.
  capabilities: {editRoles:boolean;editWorkspacePolicy:boolean;editResource:boolean;reviewPending:boolean;addProfile:boolean;editProfile:boolean;deleteProfile:boolean};
  pending?:PermissionReview;
}
export interface PermissionReview {
  id:string;revision:number;operation:PolicyOperation;title:string;description?:string;target?:string;scope:'inside'|'outside';options:{id:string;label:string}[];
}
export type SettingsCommand=
 |{kind:'add_profile'}
 |{kind:'add_profile_preset';preset:AddAgentPreset}
 |{kind:'open_mcp_manager'}
 |{kind:'open_mcp_new'}
 |{kind:'open_mcp_row';row:string;action:NativeMcpAction}
 // Native-only local draft signal; not an IPC write command.
 |{kind:'review_global_builtin';resourceId:string;resourceRevision:number;enabled:boolean}
 |{kind:'review_global_rules';savedRevision:string}
 |{kind:'edit_profile'|'delete_profile';profileId:string;profileRevision:number}
 |{kind:'set_role';profileId:string;profileRevision:number;role:AgentRole;enabled:boolean}
 |{kind:'set_workspace_policy';operation:PolicyOperation;scope:'inside'|'outside';enabled:boolean}
 |{kind:'set_policy_mode';operation:PolicyOperation;mode:PolicyMode}
 |{kind:'set_resource';resourceId:string;resourceRevision:number;level:ResourceLevel;enabled:boolean}
 |{kind:'answer_permission';reviewId:string;reviewRevision:number;optionId:string};
export interface SettingsIntent {version:1;type:'agent.settings.review';viewId:string;expectedRevision:number;scope?:ScopeIdentity;requestId:string;command:SettingsCommand}
export interface AgentSettingsHost {send(intent:SettingsIntent):void}
const record=(v:unknown):v is Record<string,unknown>=>typeof v==='object'&&v!==null&&!Array.isArray(v);
const only=(v:unknown,keys:readonly string[]):v is Record<string,unknown>=>record(v)&&Object.keys(v).every(k=>keys.includes(k));
const text=(v:unknown,max=4096):v is string=>typeof v==='string'&&v.length<=max&&!v.includes('\0');
const id=(v:unknown):v is string=>typeof v==='string'&&/^[A-Za-z0-9_.:-]{1,128}$/.test(v);
const pos=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
const count=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const bool=(v:unknown):v is boolean=>typeof v==='boolean';
const opt=(v:unknown,p:(x:unknown)=>boolean)=>v===undefined||p(v);
const one=<T extends string>(v:unknown,choices:readonly T[]):v is T=>typeof v==='string'&&(choices as readonly string[]).includes(v);
const list=(v:unknown,max:number,p:(x:unknown)=>boolean):v is unknown[]=>Array.isArray(v)&&v.length<=max&&v.every(p);
const unique=(v:unknown[],key:(v:unknown)=>unknown)=>new Set(v.map(key)).size===v.length;
const rows=(v:unknown,max:number,p:(x:unknown)=>boolean,key:string)=>list(v,max,p)&&unique(v,x=>(x as Record<string,unknown>)[key]);
const identity=(v:unknown)=>only(v,['projectId','generation','workspaceId','taskId','taskRevision'])&&id(v.projectId)&&pos(v.generation)&&opt(v.workspaceId,id)&&opt(v.taskId,id)&&opt(v.taskRevision,pos)&&((v.taskId===undefined)===(v.taskRevision===undefined));
const policies=(v:unknown)=>only(v,['edit','delete','execute','external'])&&Object.values(v).every(m=>one(m,policyModes));
const connection=(v:unknown)=>only(v,['kind','timeoutSeconds','workingDirectory','environmentRefCount','persistentAuth','requireOsIsolation','osIsolationAvailable'])&&one(v.kind,['managed','custom'])&&pos(v.timeoutSeconds)&&count(v.environmentRefCount)&&one(v.workingDirectory,['temporary','configured'])&&['persistentAuth','requireOsIsolation','osIsolationAvailable'].every(k=>bool(v[k]));
const prompt=(v:unknown)=>only(v,['template','customConfigured'])&&one(v.template,['none','deep_read','review','evidence','methods','gaps','verify','synthesis','reproduce'])&&bool(v.customConfigured);
const network=(v:unknown)=>only(v,['mode','source'])&&one(v.mode,['direct','system','explicit'])&&one(v.source,['profile','agent_default','application_default','default']);
const profileLabel=(v:unknown,max:number)=>text(v,max)&&!/[\\/\u0000-\u001f\u007f]/.test(v as string);
const publicIdentity=(v:unknown,max:number):v is string=>typeof v==='string'&&v.length>0&&v.length<=max&&!v.startsWith('/')&&!v.includes('..')&&!v.includes('://')&&!/^[A-Za-z]:\//.test(v)&&/^[A-Za-z0-9_.:/+@-]+$/.test(v);
export const publicModelLabel=(v:unknown)=>typeof v==='string'&&v.length<=64&&/^[a-z0-9.-]+$/.test(v)&&
  (()=>{const [family,...tokens]=v.split('-');return one(family,['gpt','claude','gemini','deepseek','grok','qwen','mistral','llama','o1','o3','o4'])&&
    (tokens.length>0||one(family,['o1','o3','o4']))&&tokens.every(t=>{const version=t.replace(/^[vr]/,'');const dated=/^[0-9]{8}$/.test(t)&&Number(t.slice(0,4))>=2020&&Number(t.slice(0,4))<=2099&&Number(t.slice(4,6))>=1&&Number(t.slice(4,6))<=12&&Number(t.slice(6,8))>=1&&Number(t.slice(6,8))<=31;return version.length>0&&version.length<=10&&version.split('.').every(p=>/^[0-9]{1,4}$/.test(p))||dated||one(t,['mini','nano','codex','pro','astra','preview','turbo','chat','latest','max','medium','low','high','sonnet','haiku','opus','flash','lite','thinking','reasoner','large','small','instruct','sol','carbon','neon','helium','fable','transcribe','realtime','tts'])})})();
const acpPromptOverview=(v:unknown)=>only(v,['text','image','audio','embeddedContext'])&&['text','image','audio','embeddedContext'].every(k=>bool(v[k]));
const modelOffer=(v:unknown)=>only(v,['providerId','apiModelId'])&&publicIdentity(v.providerId,128)&&publicIdentity(v.apiModelId,256);
const modelPrice=(v:unknown)=>only(v,['meter','rateMicrosPerMillionTokens','currency','readBasis','contextMinTokens','contextMaxTokensExclusive','timeStartMinute','timeEndMinute','weekdayMask','source','timezone'])&&
  v.source==='catalog_reference'&&one(v.meter,modelPriceMeters)&&opt(v.rateMicrosPerMillionTokens,count)&&opt(v.currency,x=>typeof x==='string'&&/^[A-Z]{3}$/.test(x))&&opt(v.readBasis,x=>one(x,['fresh','inclusive']))&&
  opt(v.contextMinTokens,count)&&opt(v.contextMaxTokensExclusive,x=>pos(x)&&(v.contextMinTokens===undefined||x>(v.contextMinTokens as number)))&&
  opt(v.timeStartMinute,x=>count(x)&&x<1440)&&opt(v.timeEndMinute,x=>count(x)&&x<=1440)&&((v.timeStartMinute===undefined)===(v.timeEndMinute===undefined))&&(v.timeStartMinute===undefined||v.timeStartMinute!==v.timeEndMinute)&&
  opt(v.weekdayMask,x=>pos(x)&&x<=127)&&opt(v.timezone,x=>publicIdentity(x,128));
const catalogLabel=(v:unknown):v is string=>typeof v==='string'&&v.trim()===v&&new TextEncoder().encode(v).length<=128&&/^[A-Za-z0-9\u00C0-\u00D6\u00D8-\u00F6\u00F8-\u017F\u3041-\u3096\u30A1-\u30FA\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7A3 ._()+&-]+$/u.test(v);
const catalogProvider=(v:unknown):v is string=>typeof v==='string'&&/^[a-z0-9][a-z0-9._-]{0,127}$/.test(v);
const publicCatalogEndpoints:Readonly<Record<string,string>>=Object.freeze({
 openai:'https://api.openai.com/v1','openai-audio':'https://api.openai.com/v1','openai-realtime':'https://api.openai.com/v1',
 google:'https://generativelanguage.googleapis.com/v1beta',anthropic:'https://api.anthropic.com',
 deepseek:'https://api.deepseek.com','deepseek-anthropic':'https://api.deepseek.com/anthropic'
});
function validLongDecode(v:unknown):v is ModelLongDecodeReference{
 return only(v,['defaultMaxOutputTokens','conditionalMaxOutputTokens','sharedContextTokens'])&&pos(v.defaultMaxOutputTokens)&&pos(v.conditionalMaxOutputTokens)&&
    v.conditionalMaxOutputTokens>v.defaultMaxOutputTokens&&opt(v.sharedContextTokens,n=>pos(n)&&n>=(v.conditionalMaxOutputTokens as number));
}
function validCatalogOffer(v:unknown,selectedModel:unknown):v is ModelCatalogOfferReference{
 return only(v,['providerId','providerName','publicBaseUrl','apiModelId','contextWindow','maxInputTokens','maxOutputTokens','capabilityOverrides','priceInfo','pricesTruncated','catalogLongDecode'])&&
   catalogProvider(v.providerId)&&opt(v.providerName,catalogLabel)&&opt(v.publicBaseUrl,url=>typeof url==='string'&&Object.hasOwn(publicCatalogEndpoints,v.providerId as string)&&publicCatalogEndpoints[v.providerId as string]===url)&&
   v.apiModelId===selectedModel&&publicModelLabel(v.apiModelId)&&opt(v.contextWindow,pos)&&opt(v.maxInputTokens,pos)&&opt(v.maxOutputTokens,pos)&&
   (v.contextWindow===undefined||(v.maxInputTokens===undefined||(v.maxInputTokens as number)<=(v.contextWindow as number))&&(v.maxOutputTokens===undefined||(v.maxOutputTokens as number)<=(v.contextWindow as number)))&&
   only(v.capabilityOverrides,modelCapabilityKeys)&&Object.values(v.capabilityOverrides).every(bool)&&list(v.priceInfo,64,modelPrice)&&bool(v.pricesTruncated)&&opt(v.catalogLongDecode,r=>validLongDecode(r)&&r.defaultMaxOutputTokens===v.maxOutputTokens&&(r.sharedContextTokens===undefined||r.sharedContextTokens===v.contextWindow));
}
function validCatalogReference(v:unknown,selectedModel:unknown):v is ModelCatalogReference{
 if(!only(v,['modelVendor','modelName','ambiguous','truncated','offers'])||!publicModelLabel(selectedModel)||!opt(v.modelVendor,catalogLabel)||!opt(v.modelName,catalogLabel)||!bool(v.ambiguous)||!bool(v.truncated)||!list(v.offers,64,x=>validCatalogOffer(x,selectedModel)))return false;
 const offers=v.offers as ModelCatalogOfferReference[];
 return (!v.ambiguous||v.modelVendor===undefined&&v.modelName===undefined&&offers.length===0&&!v.truncated)&&unique(offers,x=>(x as ModelCatalogOfferReference).providerId)&&offers.reduce((n,x)=>n+1+x.priceInfo.length,0)<=64&&offers.every(x=>!x.pricesTruncated||v.truncated===true);
}
/** Owner display metadata only. Null/omitted is unknown, never a false
 * capability or inferred token limit; lookup source must agree with value. */
export function validAgentModelOverview(v:unknown):v is AgentModelOverview {
  if(!only(v,['model','contextWindow','contextSource','maxInputTokens','maxInputSource','maxOutputTokens','maxOutputSource','source','capabilities','capabilitySource','acpPromptCapabilities','offerId','priceInfo','catalogReference','catalogLongDecode'])||
    !one(v.source,modelInformationSources)||!opt(v.model,publicModelLabel)||!only(v.capabilities,modelCapabilityKeys)||!Object.values(v.capabilities).every(bool)||
    !opt(v.acpPromptCapabilities,acpPromptOverview)||!opt(v.offerId,modelOffer)||!list(v.priceInfo,64,modelPrice))return false;
  const source=v.source,scalar=(value:unknown,origin:unknown)=>value===undefined?origin===undefined:pos(value)&&one(origin,['acp','catalog_reference'])&&(source==='acp_with_catalog_reference'||source===origin);
  return scalar(v.contextWindow,v.contextSource)&&scalar(v.maxInputTokens,v.maxInputSource)&&scalar(v.maxOutputTokens,v.maxOutputSource)&&
    (v.capabilitySource===undefined?Object.keys(v.capabilities).length===0:source!=='acp'&&v.capabilitySource==='catalog_reference')&&
    (v.catalogLongDecode===undefined||source!=='acp'&&publicModelLabel(v.model)&&validLongDecode(v.catalogLongDecode)&&!(v.catalogReference&&typeof v.catalogReference==='object'&&'ambiguous' in v.catalogReference&&v.catalogReference.ambiguous===true)&&
      (v.maxOutputSource==='acp'||v.maxOutputSource==='catalog_reference'&&v.maxOutputTokens===v.catalogLongDecode.defaultMaxOutputTokens)&&
      (v.catalogLongDecode.sharedContextTokens===undefined||v.contextSource==='acp'||v.contextSource==='catalog_reference'&&v.contextWindow===v.catalogLongDecode.sharedContextTokens))&&
    (v.catalogReference===undefined||source!=='acp'&&validCatalogReference(v.catalogReference,v.model))&&(v.acpPromptCapabilities===undefined||source!=='catalog_reference')&&(v.offerId===undefined||source!=='acp')&&
    ((v.priceInfo as unknown[]).length===0||v.offerId!==undefined&&source!=='acp');
}
const publicThinkingLabel=(v:unknown)=>one(v,['none','off','minimal','low','medium','high','xhigh','max','auto','default','extra-high'] as const);
function profileProbeChoices(v:unknown):boolean{
 if(!only(v,['model','thinking'])||Object.keys(v).length===0)return false;
 return Object.entries(v).every(([kind,c])=>only(c,['values','selected','current'])&&
    list(c.values,64,kind==='model'?publicModelLabel:publicThinkingLabel)&&c.values.length>0&&unique(c.values,x=>x)&&
    pos(c.selected)&&c.selected<=c.values.length+1&&c.values.includes(c.current));
}
const profile=(v:unknown)=>only(v,['id','revision','name','enabled','roles','provider','model','thinking','contextBudget','capabilities','transport','toolCount','policies','connection','prompt','network','modelConfigured','thinkingConfigured','modelOverview','probeChoices','probeStatus'])&&id(v.id)&&pos(v.revision)&&text(v.name,256)&&bool(v.enabled)&&list(v.roles,8,x=>one(x,agentRoles))&&unique(v.roles,x=>x)&&opt(v.provider,x=>profileLabel(x,256))&&opt(v.model,x=>profileLabel(x,256))&&opt(v.thinking,x=>profileLabel(x,128))&&opt(v.contextBudget,pos)&&opt(v.capabilities,x=>list(x,16,y=>text(y,128))&&unique(x,y=>y))&&opt(v.transport,x=>one(x,['native','xml','both']))&&opt(v.toolCount,count)&&opt(v.policies,policies)&&opt(v.connection,connection)&&opt(v.prompt,prompt)&&opt(v.network,network)&&opt(v.modelConfigured,bool)&&opt(v.thinkingConfigured,bool)&&opt(v.modelOverview,validAgentModelOverview)&&opt(v.probeChoices,profileProbeChoices)&&opt(v.probeStatus,x=>one(x,['ready','failed','closed'] as const))&&(v.probeChoices===undefined||v.probeStatus==='ready');
const resource=(v:unknown)=>only(v,['id','revision','name','level','module','selected','effective','applied','editable'])&&id(v.id)&&pos(v.revision)&&text(v.name,256)&&one(v.level,['global','workspace','task'])&&one(v.module,['skills','workflows','mcp','rules'])&&bool(v.selected)&&bool(v.effective)&&opt(v.applied,bool)&&bool(v.editable)&&(!v.effective||v.selected);
const workspace=(v:unknown)=>only(v,['operation','inside','outside','insideEditable','outsideEditable','effectiveInside','effectiveOutside','reviewerAvailable','mode','allowedModes'])&&one(v.operation,policyOperations)&&['inside','outside','insideEditable','outsideEditable'].every(k=>bool(v[k]))&&['effectiveInside','effectiveOutside','reviewerAvailable'].every(k=>opt(v[k],bool))&&opt(v.mode,x=>one(x,policyModes))&&opt(v.allowedModes,x=>list(x,3,y=>one(y,policyModes))&&unique(x,y=>y))&&(!v.allowedModes||v.mode!==undefined);
const roleBinding=(v:unknown)=>only(v,['id','revision','role','name','profileId','profileRevision','preferred','available'])&&id(v.id)&&pos(v.revision)&&one(v.role,researchAgentRoles)&&text(v.name,256)&&id(v.profileId)&&opt(v.profileRevision,pos)&&bool(v.preferred)&&bool(v.available)&&(!v.available||v.profileRevision!==undefined);
const capabilityKeys=['editRoles','editWorkspacePolicy','editResource','reviewPending','addProfile','editProfile','deleteProfile'] as const;
const pending=(v:unknown)=>only(v,['id','revision','operation','title','description','target','scope','options'])&&id(v.id)&&pos(v.revision)&&one(v.operation,policyOperations)&&text(v.title,256)&&opt(v.description,x=>text(x,4096))&&opt(v.target,x=>text(x,1024))&&one(v.scope,['inside','outside'])&&rows(v.options,8,x=>only(x,['id','label'])&&id(x.id)&&text(x.label,128),'id')&&(v.options as unknown[]).length>0;
function validOwnerRuleLayer(v:unknown):v is OwnerRuleLayer{
 return only(v,['level','savedRevision','title','rules'])&&one(v.level,['global','research','task'])&&
 typeof v.savedRevision==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(v.savedRevision)&&BigInt(v.savedRevision)<=18446744073709551615n&&
 opt(v.title,x=>text(x,256))&&(v.level!=='global'||v.title===undefined)&&list(v.rules,8,validOwnerRuleText)&&
 (v.savedRevision!=='0'||(v.rules as unknown[]).length===0);
}
function savedMcpPreset(value:unknown):value is SavedMcpPreset{
 if(!only(value,['name','kind','state'])||value.kind!=='outbound'||value.state!=='saved'||typeof value.name!=='string')return false;
 // Exact saved preset display name boundary. Backend verifies the real
 // stored preset and live credential guard before any local presentation.
 const name=value.name,lower=name.replace(/[A-Z]/g,c=>c.toLowerCase());
 return name.length>0&&name===name.trim()&&new TextEncoder().encode(name).length<=128&&
  !/[\\/\p{Cc}\p{Cs}\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(name)&&
  !['bearer ','authorization:','-----begin','password=','password:','secret=','secret:','api_key=','apikey=','api key:','access_token=','refresh_token=','token=','token:','sk-','ghp_','github_pat_','eyj','x-amz-signature'].some(prefix=>lower.includes(prefix));
}
function validNativeMcpPanel(v:unknown):v is NativeMcpPanel{
 if(!only(v,['presets','rows'])||!one(v.presets,['available','unavailable'] as const)||!rows(v.rows,128,r=>{
  if(!only(r,['alias','name','kind','status'])||typeof r.alias!=='string'||!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(r.alias)||
     !savedMcpPreset({name:r.name,kind:'outbound',state:'saved'}))return false;
  return r.kind==='preset'?v.presets==='available'&&r.status==='saved':r.kind==='connection'&&one(r.status,['ready','busy','revoked'] as const);
 },'alias'))return false;
 const rowsValue=v.rows as NativeMcpRow[];
 return rowsValue.filter(r=>r.kind==='preset').length<=64&&rowsValue.filter(r=>r.kind==='connection').length<=64;
}
function builtinResource(row:ResourceRow,revision:number):boolean{
 return row.level==='global'&&(row.module==='skills'||row.module==='workflows')&&
   new RegExp('^builtin[.]'+row.module+'[.][a-z][a-z0-9-]{0,63}$').test(row.id)&&row.revision===revision&&
   !row.editable&&row.applied===undefined&&row.effective===row.selected&&!!row.name.trim();
}
export function decodeAgentSettings(value:unknown,ownerChannel:boolean,nativeForm=false):SettingsSnapshot|undefined {
  if(!only(value,['version','viewId','revision','locale','scope','profiles','roleBindings','resources','workspacePolicy','capabilities','pending','ownerRules','mcpPresets','addAgentChoices','nativeMcpManager','nativeMcpPanel','nativeGlobalBuiltin','nativeGlobalRules'])||value.version!==1||!id(value.viewId)||!pos(value.revision)||!one(value.locale,['zh-CN','en-US'])||!opt(value.scope,identity)||!opt(value.profiles,x=>rows(x,64,profile,'id'))||!opt(value.roleBindings,x=>rows(x,256,roleBinding,'id'))||!opt(value.resources,x=>rows(x,1536,resource,'id'))||!opt(value.workspacePolicy,x=>rows(x,6,workspace,'operation'))||!only(value.capabilities,capabilityKeys)||!capabilityKeys.every(k=>bool((value.capabilities as Record<string,unknown>)[k]))||!opt(value.pending,pending)||value.ownerRules!==undefined&&(!ownerChannel||!rows(value.ownerRules,3,validOwnerRuleLayer,'level')))return;
  const s=value as unknown as SettingsSnapshot,c=s.capabilities;
  if(Object.hasOwn(value,'nativeGlobalBuiltin')&&(!ownerChannel||!nativeForm||value.nativeGlobalBuiltin!==true||s.scope!==undefined||
     c.editResource||!s.resources?.length||s.resources.length>16||s.resources.some(row=>!builtinResource(row,s.revision))))return;
  if(Object.hasOwn(value,'nativeGlobalRules')&&(!ownerChannel||!nativeForm||value.nativeGlobalRules!==true||s.scope!==undefined||
    c.editResource||s.ownerRules?.length!==1||s.ownerRules[0]?.level!=='global'))return;
  if(Object.hasOwn(value,'nativeMcpManager')&&(!ownerChannel||!nativeForm||value.nativeMcpManager!==true||s.scope!==undefined))return;
  if(Object.hasOwn(value,'nativeMcpPanel')&&(!ownerChannel||!nativeForm||s.scope!==undefined||s.nativeMcpManager!==true||!validNativeMcpPanel(value.nativeMcpPanel)))return;
  if(value.addAgentChoices!==undefined&&(!ownerChannel||!nativeForm||s.scope!==undefined||!c.addProfile||
    !rows(value.addAgentChoices,5,x=>only(x,['preset','status'])&&one(x.preset,addAgentPresets)&&
     (x.preset==='custom'?x.status==='manual':one(x.status,['found','missing','scanning','unsupported','unavailable'] as const)),'preset')||
    (value.addAgentChoices as unknown[]).length!==5))return;
  // Saved device-global rows have no task/workspace scope or action flags.
  // Equal names can represent distinct saved presets; never invent IDs.
  if(value.mcpPresets!==undefined&&(!ownerChannel||s.scope!==undefined||!list(value.mcpPresets,64,savedMcpPreset)))return;
  // Even a forged payload with valid fields cannot turn the unprivileged lane
  // into an owner settings channel. It cannot carry pending private reviews.
  if(!ownerChannel&&(Object.values(c).some(Boolean)||s.pending||s.profiles||s.roleBindings||s.resources||s.workspacePolicy))return;
  if(s.profiles?.some(p=>(p.probeChoices!==undefined||p.probeStatus!==undefined))&&(!ownerChannel||s.scope!==undefined||!c.editProfile))return;
  if(c.reviewPending!==!!s.pending)return;
  if((s.workspacePolicy||s.roleBindings)&&!s.scope)return;
  for(const r of s.resources??[]){if(r.level==='workspace'&&!s.scope?.workspaceId||r.level==='task'&&!s.scope?.taskId||r.editable&&!c.editResource)return}
  for(const r of s.workspacePolicy??[]){if((r.insideEditable||r.outsideEditable||r.allowedModes?.length)&&!c.editWorkspacePolicy)return}
  return s;
}
/** Device-global owner read only. Never infer project/task configuration,
 * a pending permission review, workspace authority or an MCP grant here. */
export function decodeNativeAgentSettingsOwnerSnapshot(raw:unknown):SettingsSnapshot|undefined{
 const s=decodeAgentSettings(raw,true,true);
 if(!s||!s.profiles||s.scope!==undefined||s.roleBindings!==undefined||s.workspacePolicy!==undefined||s.pending!==undefined||
    s.capabilities.editResource||s.capabilities.editWorkspacePolicy||s.capabilities.reviewPending||
    s.resources?.some(r=>r.level!=='global'||(r.module!=='skills'&&r.module!=='workflows')||r.editable||r.applied!==undefined)||
    s.ownerRules?.some(r=>r.level!=='global'))return;
 return s;
}
export function decodeNativeAgentSettingsReadOnlySnapshot(raw:unknown):SettingsSnapshot|undefined{
 const next=decodeNativeAgentSettingsOwnerSnapshot(raw);
 return next&&next.nativeMcpManager===undefined&&next.nativeGlobalBuiltin===undefined&&next.nativeGlobalRules===undefined&&next.addAgentChoices===undefined&&Object.values(next.capabilities).every(value=>value===false)?next:undefined;
}
const sameIdentity=(a:ScopeIdentity|undefined,b:ScopeIdentity|undefined)=>
  a===undefined?b===undefined:b!==undefined&&a.projectId===b.projectId&&a.generation===b.generation&&a.workspaceId===b.workspaceId&&a.taskId===b.taskId&&a.taskRevision===b.taskRevision;
/** Exact-current-state intent matcher. Native host still independently
 * validates view/session identity and current registry/role/workspace scope,
 * prepares an exact effect, confirms with owner and commits if authorized.
 * A blocked command can never fall back to a direct network or file API. */
export function matchSettingsIntent(s:SettingsSnapshot,value:unknown,ownerChannel:boolean,nativeForm=false):SettingsCommand|undefined {
  if(!ownerChannel||!only(value,['version','type','viewId','expectedRevision','scope','requestId','command'])||value.version!==1||value.type!=='agent.settings.review'||value.viewId!==s.viewId||value.expectedRevision!==s.revision||!id(value.requestId)||!opt(value.scope,identity)||!sameIdentity(s.scope,value.scope as ScopeIdentity|undefined)||!record(value.command))return;
  const c=value.command,cap=s.capabilities;
  if(c.kind==='add_profile'&&cap.addProfile&&only(c,['kind']))return c as SettingsCommand;
  if(c.kind==='add_profile_preset'&&nativeForm&&cap.addProfile&&s.scope===undefined&&only(c,['kind','preset'])&&s.addAgentChoices?.some(x=>x.preset===c.preset))return c as SettingsCommand;
  if(c.kind==='review_global_rules'&&nativeForm&&s.scope===undefined&&s.nativeGlobalRules===true&&!cap.editResource&&
     only(c,['kind','savedRevision'])&&s.ownerRules?.length===1&&s.ownerRules[0]?.level==='global'&&c.savedRevision===s.ownerRules[0]?.savedRevision)return c as SettingsCommand;
  if(c.kind==='review_global_builtin'&&nativeForm&&s.scope===undefined&&s.nativeGlobalBuiltin===true&&!cap.editResource&&
     only(c,['kind','resourceId','resourceRevision','enabled'])&&bool(c.enabled)){
    const row=s.resources?.find(row=>row.id===c.resourceId&&row.revision===c.resourceRevision&&builtinResource(row,s.revision));
    if(row&&row.selected!==c.enabled)return c as SettingsCommand;
  }
  if(c.kind==='open_mcp_manager'&&nativeForm&&s.scope===undefined&&s.nativeMcpManager===true&&only(c,['kind']))return c as SettingsCommand;
  if(nativeForm&&s.scope===undefined&&s.nativeMcpManager===true&&s.nativeMcpPanel){
   if(c.kind==='open_mcp_new'&&only(c,['kind']))return {kind:'open_mcp_new'};
   if(c.kind==='open_mcp_row'&&only(c,['kind','row','action'])){
    const row=s.nativeMcpPanel.rows.find(r=>r.alias===c.row);
    if(row&&nativeMcpAllows(row,c.action))return {kind:'open_mcp_row',row:row.alias,action:c.action};
   }
  }
  if(c.kind==='edit_profile'||c.kind==='delete_profile'||c.kind==='set_role'){
    const p=s.profiles?.find(p=>p.id===c.profileId&&p.revision===c.profileRevision);
    if(!p)return;
    if(c.kind==='set_role'){
      if(cap.editRoles&&only(c,['kind','profileId','profileRevision','role','enabled'])&&one(c.role,agentRoles)&&bool(c.enabled)&&p.roles.includes(c.role)!==c.enabled)return c as SettingsCommand;
    }else if((c.kind==='edit_profile'?cap.editProfile:cap.deleteProfile)&&only(c,['kind','profileId','profileRevision']))return c as SettingsCommand;
  }
  if(c.kind==='set_workspace_policy'&&cap.editWorkspacePolicy&&s.scope?.workspaceId&&only(c,['kind','operation','scope','enabled'])&&one(c.operation,policyOperations)&&one(c.scope,['inside','outside'])&&bool(c.enabled)){
    const row=s.workspacePolicy?.find(r=>r.operation===c.operation);if(row&&(c.scope==='inside'?row.insideEditable&&row.inside!==c.enabled:row.outsideEditable&&row.outside!==c.enabled))return c as SettingsCommand;
  }
  if(c.kind==='set_policy_mode'&&cap.editWorkspacePolicy&&s.scope?.workspaceId&&only(c,['kind','operation','mode'])&&one(c.operation,policyOperations)&&one(c.mode,policyModes)){
    const mode=c.mode,row=s.workspacePolicy?.find(r=>r.operation===c.operation);if(row?.allowedModes?.includes(mode)&&row.mode!==mode&&(mode!=='reviewer'||row.reviewerAvailable===true))return c as SettingsCommand;
  }
  if(c.kind==='set_resource'&&cap.editResource&&only(c,['kind','resourceId','resourceRevision','level','enabled'])&&bool(c.enabled)){
    const row=s.resources?.find(r=>r.id===c.resourceId&&r.revision===c.resourceRevision&&r.level===c.level);if(row?.editable&&row.selected!==c.enabled)return c as SettingsCommand;
  }
  if(c.kind==='answer_permission'&&cap.reviewPending&&only(c,['kind','reviewId','reviewRevision','optionId'])&&s.pending?.id===c.reviewId&&s.pending?.revision===c.reviewRevision&&s.pending?.options.some(o=>o.id===c.optionId))return c as SettingsCommand;
  return undefined;
}
