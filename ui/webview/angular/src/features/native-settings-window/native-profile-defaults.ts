import {computed,Injectable,signal} from '@angular/core';
import {agentRoles,matchSettingsIntent,type AgentProfileRow,type ProfileProbeKind,type AgentRole,type SettingsIntent,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';
import {fullRoleName} from '../agent-settings/settings-presentation';

const MAX_CONTEXT_BUDGET=4_294_967_295;
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
export type DefaultsRoles=Record<AgentRole,boolean>;
export interface NativeDefaultsCommand {
 readonly kind:'apply_profile_defaults';readonly profileId:string;readonly profileRevision:number;
 /** Canonical positive decimal or explicit default (no extra local limit). */
 readonly contextBudget:string;readonly roles:Readonly<DefaultsRoles>;
}
export type NativeConfigurationCommand=Omit<NativeDefaultsCommand,'kind'>&{
 readonly kind:'apply_profile_configuration';readonly name?:string;readonly enabled:boolean;readonly timeoutSeconds:number;
 readonly choices?:Readonly<Partial<Record<ProfileProbeKind,number>>>;
};
export type NativeProfileApplyCommand=NativeDefaultsCommand|NativeConfigurationCommand;
export type NativeDefaultsIntent=Omit<SettingsIntent,'command'|'scope'>&{command:NativeProfileApplyCommand};
export type NativeProbeCommand={kind:'review_profile_probe';profileId:string;profileRevision:number};
export type NativeProbeIntent=Omit<SettingsIntent,'command'|'scope'>&{command:NativeProbeCommand};
const probeKinds=['model','thinking'] as const;
function exactEnvelope(current:SettingsSnapshot,raw:unknown):raw is Record<string,unknown>&{command:Record<string,unknown>}{
 return current.scope===undefined&&current.capabilities.editProfile&&record(raw)&&
   exact(raw,['version','type','viewId','expectedRevision','requestId','command'])&&raw.version===1&&raw.type==='agent.settings.review'&&
   raw.viewId===current.viewId&&raw.expectedRevision===current.revision&&typeof raw.requestId==='string'&&
   /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(raw.requestId)&&record(raw.command);
}
export function matchNativeProbe(current:SettingsSnapshot,raw:unknown):NativeProbeCommand|undefined{
 if(!exactEnvelope(current,raw))return;
 const c=raw.command;if(c.kind!=='review_profile_probe'||!exact(c,['kind','profileId','profileRevision']))return;
 const p=current.profiles?.find(p=>p.id===c.profileId&&p.revision===c.profileRevision&&p.enabled);
 return p?{kind:'review_profile_probe',profileId:p.id,profileRevision:p.revision}:undefined;
}
function probePatch(p:AgentProfileRow,raw:unknown):Partial<Record<ProfileProbeKind,number>>|undefined{
 if(!record(raw)||Object.keys(raw).length<1||Object.keys(raw).length>2)return;
 const result:Partial<Record<ProfileProbeKind,number>>={};
 for(const [key,index] of Object.entries(raw)){
  if(!probeKinds.includes(key as ProfileProbeKind)||typeof index!=='number'||!Number.isInteger(index))return;
  const descriptor=p.probeChoices?.[key as ProfileProbeKind];
  if(!descriptor||index<1||index>descriptor.values.length+1||index===descriptor.selected)return;
  result[key as ProfileProbeKind]=index;
 }
 return result;
}

const roleValues=(p:AgentProfileRow):DefaultsRoles=>Object.fromEntries(agentRoles.map(r=>[r,p.roles.includes(r)])) as DefaultsRoles;
function canonicalBudget(value:string):string|undefined{
 const s=value.trim();if(!s)return 'default';
 if(s.length>32||!/^\d+[kKmM]?$/.test(s))return;
 const suffix=s.at(-1)!.toLowerCase(),scale=suffix==='k'?1000:suffix==='m'?1_000_000:1;
 const count=Number(scale===1?s:s.slice(0,-1))*scale;
 return Number.isInteger(count)&&count>0&&count<=MAX_CONTEXT_BUDGET?String(count):undefined;
}
function savedBudget(profile:AgentProfileRow):string|undefined{
 const n=profile.contextBudget;
 if(n===undefined)return 'default';
 return Number.isInteger(n)&&n>0&&n<=MAX_CONTEXT_BUDGET?String(n):undefined;
}
function savedTimeout(profile:AgentProfileRow):number|undefined{
 const n=profile.connection?.timeoutSeconds;
 return n!==undefined&&Number.isInteger(n)&&n>=1&&n<=3600?n:undefined;
}
function canonicalTimeout(value:string):number|undefined{
 const s=value.trim();if(s.length>10||!/^\d+$/.test(s))return;
 const n=Number(s);return Number.isInteger(n)&&n>=1&&n<=3600?n:undefined;
}
function safeConfigurationName(value:string):boolean{
 const lower=value.replace(/[A-Z]/g,c=>c.toLowerCase());
 return !!value.trim()&&value===value.trim()&&new TextEncoder().encode(value).length<=256&&
  !/[\\/\p{Cc}\p{Cs}\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(value)&&
  !['sk-','sk_','aiza','ghp_','gho_','github_pat_','bearer ','authorization:','password=','password:','secret=','secret:','api_key=','apikey=','api key:','access_token=','refresh_token=','token=','-----begin','eyj','x-amz-signature'].some(prefix=>lower.includes(prefix));
}
/** Only the dedicated physical settings owner may call this matcher.
 * Deliberately not added to the shared/general settings-control contract. */
export function matchNativeDefaults(current:SettingsSnapshot,raw:unknown):NativeProfileApplyCommand|undefined{
 if(current.scope!==undefined||!current.capabilities.editProfile||!record(raw)||
  !exact(raw,['version','type','viewId','expectedRevision','requestId','command'])||raw.version!==1||raw.type!=='agent.settings.review'||
  raw.viewId!==current.viewId||raw.expectedRevision!==current.revision||
  typeof raw.requestId!=='string'||!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(raw.requestId)||
  !record(raw.command))return;
 const c=raw.command;
 const keys=['kind','profileId','profileRevision','contextBudget','roles'];
 const config=c.kind==='apply_profile_configuration';
 if(config){
  const expected=[...keys,'enabled','timeoutSeconds',...(Object.hasOwn(c,'name')?['name']:[]),...(Object.hasOwn(c,'choices')?['choices']:[])];
  if(!exact(c,expected)||typeof c.enabled!=='boolean'||typeof c.timeoutSeconds!=='number'||!Number.isInteger(c.timeoutSeconds)||c.timeoutSeconds<1||c.timeoutSeconds>3600||
   (Object.hasOwn(c,'name')&&(typeof c.name!=='string'||!safeConfigurationName(c.name))))return;
 }else if(c.kind!=='apply_profile_defaults'||!exact(c,keys))return;
 if(typeof c.contextBudget!=='string'||(c.contextBudget!=='default'&&canonicalBudget(c.contextBudget)!==c.contextBudget)||
  !record(c.roles)||!exact(c.roles,agentRoles)||!agentRoles.every(r=>typeof (c.roles as Record<string,unknown>)[r]==='boolean'))return;
 const p=current.profiles?.find(p=>p.id===c.profileId&&p.revision===c.profileRevision);
 if(!p)return;const previous=savedBudget(p);if(previous===undefined)return;
 const roles=Object.fromEntries(agentRoles.map(r=>[r,(c.roles as Record<string,unknown>)[r]])) as DefaultsRoles;
 const rolesChanged=agentRoles.some(r=>p.roles.includes(r)!==roles[r]);
 if(rolesChanged&&!current.capabilities.editRoles)return;
 const defaultsChanged=previous!==c.contextBudget||rolesChanged;
 if(config){
  const oldTimeout=savedTimeout(p);if(oldTimeout===undefined||typeof c.enabled!=='boolean'||typeof c.timeoutSeconds!=='number')return;
  const name=typeof c.name==='string'?c.name:undefined;
  const choices=Object.hasOwn(c,'choices')?probePatch(p,c.choices):undefined;
  if(Object.hasOwn(c,'choices')&&!choices)return;
  if(!choices&&!defaultsChanged&&c.enabled===p.enabled&&c.timeoutSeconds===oldTimeout&&(name===undefined||name===p.name))return;
  return {kind:'apply_profile_configuration',profileId:p.id,profileRevision:p.revision,contextBudget:c.contextBudget,roles,
   enabled:c.enabled,timeoutSeconds:c.timeoutSeconds,...(name===undefined?{}:{name}),...(choices?{choices}:{})};
 }
 if(!defaultsChanged)return;
 return {kind:'apply_profile_defaults',profileId:p.id,profileRevision:p.revision,contextBudget:c.contextBudget,roles};
}
type Opened={readonly snapshot:SettingsSnapshot;readonly epoch:number;readonly profile:AgentProfileRow;readonly requestId:string};
/** Local, ephemeral Angular draft only. No pending write or optimistic
 * profile update. All authoritative data and source/epoch comes from the
 * real owner snapshot. Cancellation never crosses the bridge. */
@Injectable()
export class NativeProfileDefaultsStore{
 private readonly selected=signal<Opened|null>(null);
 readonly budget=signal('');
 readonly name=signal('');
 readonly enabled=signal(false);
 readonly timeout=signal('');
 private readonly roleState=signal<DefaultsRoles|null>(null);
 private readonly selections=signal<Partial<Record<ProfileProbeKind,number>>>({});
 readonly view=computed(()=>{
  const active=this.selected(),roles=this.roleState();if(!active||!roles)return null;
  const lang=active.snapshot.locale,zh=lang==='zh-CN',p=active.profile,overview=p.modelOverview;
  const context=overview?.contextWindow===undefined?undefined:{value:overview.contextWindow.toLocaleString(lang),reference:overview.contextSource==='catalog_reference'};
  const maxOutput=overview?.maxOutputTokens===undefined?undefined:{value:overview.maxOutputTokens.toLocaleString(lang),reference:overview.maxOutputSource==='catalog_reference'};
  const oldTimeout=savedTimeout(p),metadataAvailable=oldTimeout!==undefined;
  const name=this.name()===p.name?p.name:this.name().trim();
  const timeout=metadataAvailable?canonicalTimeout(this.timeout()):undefined;
  const metadataChanged=metadataAvailable&&(name!==p.name||this.enabled()!==p.enabled||timeout!==oldTimeout);
  const probeOptions=probeKinds.flatMap(kind=>{
   const descriptor=p.probeChoices?.[kind];if(!descriptor||!metadataAvailable)return [];
   return [{kind,items:[{index:1,label:zh?'默认':'Default'},...descriptor.values.map((label,i)=>({index:i+2,label}))],
     current:descriptor.current,selected:this.selections()[kind]??descriptor.selected}];
  });
  const probeChanged=probeOptions.some(o=>o.selected!==p.probeChoices?.[o.kind]?.selected);
  const validMetadata=!metadataAvailable||((name===p.name||safeConfigurationName(name))&&timeout!==undefined);
  return {name:p.name,lang,zh,context,maxOutput,ordinaryOutput:overview?.catalogLongDecode!==undefined&&overview.maxOutputSource==='catalog_reference',
   model:probeOptions.some(o=>o.kind==='model')?undefined:overview?.model??p.model,thinking:probeOptions.some(o=>o.kind==='thinking')?undefined:p.thinking,probeStatus:p.probeStatus,connection:p.connection,metadataAvailable,metadataChanged,probeOptions,probeChanged,canProbe:p.enabled,
   roles:agentRoles.map(key=>({key,label:fullRoleName(lang,key),checked:roles[key],disabled:!active.snapshot.capabilities.editRoles})),
   valid:canonicalBudget(this.budget())!==undefined&&validMetadata,
   changed:probeChanged||metadataChanged||savedBudget(p)!==canonicalBudget(this.budget())||agentRoles.some(r=>p.roles.includes(r)!==roles[r])};
 });
 open(snapshot:SettingsSnapshot|null,request:SettingsIntent,epoch:number):boolean{
  if(this.selected()||!snapshot||snapshot.scope!==undefined||!snapshot.capabilities.editProfile)return false;
  const edit=matchSettingsIntent(snapshot,request,true);
  if(!edit||(edit.kind!=='edit_profile'&&edit.kind!=='set_role'))return false;
  const profile=snapshot.profiles?.find(p=>p.id===edit.profileId&&p.revision===edit.profileRevision);if(!profile||savedBudget(profile)===undefined)return false;
  this.selected.set({snapshot,epoch,profile,requestId:request.requestId});
  this.budget.set(profile.contextBudget===undefined?'':String(profile.contextBudget));
  this.name.set(profile.name);this.enabled.set(profile.enabled);this.timeout.set(savedTimeout(profile)===undefined?'':String(savedTimeout(profile)));
  this.selections.set({});
  // Seed only a validated requested role toggle in the local draft. The
  // saved profile remains unchanged until the existing exact Apply CAS.
  const roles=roleValues(profile);
  if(edit.kind==='set_role')roles[edit.role]=edit.enabled;
  this.roleState.set(roles);return true;
 }
 close():boolean{const existed=this.selected()!==null;this.selected.set(null);this.roleState.set(null);this.selections.set({});this.budget.set('');this.name.set('');this.enabled.set(false);this.timeout.set('');return existed}
 current(snapshot:SettingsSnapshot|null,epoch:number):boolean{
  const active=this.selected();return !!active&&active.snapshot===snapshot&&active.epoch===epoch;
 }
 setBudget(value:unknown):void{if(this.selected()&&typeof value==='string')this.budget.set(value.slice(0,33))}
 setName(value:unknown):void{const p=this.selected()?.profile;if(p&&savedTimeout(p)!==undefined&&typeof value==='string')this.name.set(value.slice(0,257))}
 setTimeout(value:unknown):void{const p=this.selected()?.profile;if(p&&savedTimeout(p)!==undefined&&typeof value==='string')this.timeout.set(value.slice(0,11))}
 setEnabled(event:Event):void{const p=this.selected()?.profile;if(p&&savedTimeout(p)!==undefined&&event.target instanceof HTMLInputElement)this.enabled.set(event.target.checked)}

 setRole(role:AgentRole,event:Event):void{
  if(!this.selected()?.snapshot.capabilities.editRoles||!agentRoles.includes(role)||!(event.target instanceof HTMLInputElement))return;
  const checked=event.target.checked;
  this.roleState.update(old=>old?{...old,[role]:checked}:old);
 }
 setProbe(kind:ProfileProbeKind,event:Event):void{
  const d=this.selected()?.profile.probeChoices?.[kind];
  if(!d||!(event.target instanceof HTMLSelectElement))return;
  const index=Number(event.target.value);if(Number.isInteger(index)&&index>=1&&index<=d.values.length+1)this.selections.update(old=>({...old,[kind]:index}));
 }
 probeIntent(snapshot:SettingsSnapshot|null,epoch:number):NativeProbeIntent|undefined{
  const current=this.selected(),view=this.view();if(!current||!view||view.changed||!view.canProbe||!this.current(snapshot,epoch))return;
  return {version:1,type:'agent.settings.review',viewId:current.snapshot.viewId,expectedRevision:current.snapshot.revision,requestId:current.requestId,
   command:{kind:'review_profile_probe',profileId:current.profile.id,profileRevision:current.profile.revision}};
 }
 fullEditorIntent(snapshot:SettingsSnapshot|null,epoch:number):SettingsIntent|undefined{
  const current=this.selected(),view=this.view();if(!current||!view||view.changed||!this.current(snapshot,epoch))return;
  return {version:1,type:'agent.settings.review',viewId:current.snapshot.viewId,expectedRevision:current.snapshot.revision,requestId:current.requestId,
   command:{kind:'edit_profile',profileId:current.profile.id,profileRevision:current.profile.revision}};
 }
 intent(snapshot:SettingsSnapshot|null,epoch:number):NativeDefaultsIntent|undefined{
  const current=this.selected(),roles=this.roleState();if(!current||!roles||!this.current(snapshot,epoch))return;
  const budget=canonicalBudget(this.budget());if(budget===undefined)return;
  const p=current.profile,base={version:1 as const,type:'agent.settings.review' as const,viewId:current.snapshot.viewId,expectedRevision:current.snapshot.revision,requestId:current.requestId};
  // Apply is not a hidden full-editor handoff. No-op cannot write or
  // select another operation; the complete editor has its own explicit UI.
  const vm=this.view();if(!vm?.valid||!vm.changed)return;
  const basic={profileId:p.id,profileRevision:p.revision,contextBudget:budget,roles:{...roles}};
  let raw:NativeDefaultsIntent;
  if(vm.metadataChanged||vm.probeChanged){
   const timeout=canonicalTimeout(this.timeout());if(timeout===undefined)return;
   const name=this.name()===p.name?p.name:this.name().trim();
   const choices=Object.fromEntries(vm.probeOptions.filter(o=>o.selected!==p.probeChoices?.[o.kind]?.selected).map(o=>[o.kind,o.selected]));
   raw={...base,command:{kind:'apply_profile_configuration',...basic,enabled:this.enabled(),timeoutSeconds:timeout,...(name===p.name?{}:{name}),...(vm.probeChanged?{choices}:{})}};
  }else raw={...base,command:{kind:'apply_profile_defaults',...basic}};
  const command=matchNativeDefaults(current.snapshot,raw);return command?{...base,command}:undefined;
 }
}
