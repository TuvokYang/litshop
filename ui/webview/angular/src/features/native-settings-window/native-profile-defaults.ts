import {computed,Injectable,signal} from '@angular/core';
import {agentRoles,matchSettingsIntent,type AgentProfileRow,type AgentRole,type SettingsIntent,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';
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
export type NativeDefaultsIntent=Omit<SettingsIntent,'command'|'scope'>&{command:NativeDefaultsCommand};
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
/** Only the dedicated physical settings owner may call this matcher.
 * Deliberately not added to the shared/general settings-control contract. */
export function matchNativeDefaults(current:SettingsSnapshot,raw:unknown):NativeDefaultsCommand|undefined{
 if(current.scope!==undefined||!current.capabilities.editProfile||!record(raw)||
  !exact(raw,['version','type','viewId','expectedRevision','requestId','command'])||raw.version!==1||raw.type!=='agent.settings.review'||
  raw.viewId!==current.viewId||raw.expectedRevision!==current.revision||
  typeof raw.requestId!=='string'||!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(raw.requestId)||
  !record(raw.command))return;
 const c=raw.command;
 if(!exact(c,['kind','profileId','profileRevision','contextBudget','roles'])||c.kind!=='apply_profile_defaults'||
  typeof c.contextBudget!=='string'||(c.contextBudget!=='default'&&canonicalBudget(c.contextBudget)!==c.contextBudget)||
  !record(c.roles)||!exact(c.roles,agentRoles)||!agentRoles.every(r=>typeof (c.roles as Record<string,unknown>)[r]==='boolean'))return;
 const p=current.profiles?.find(p=>p.id===c.profileId&&p.revision===c.profileRevision);
 if(!p)return;const previous=savedBudget(p);if(previous===undefined)return;
 const roles=Object.fromEntries(agentRoles.map(r=>[r,(c.roles as Record<string,unknown>)[r]])) as DefaultsRoles;
 const rolesChanged=agentRoles.some(r=>p.roles.includes(r)!==roles[r]);
 if((previous===c.contextBudget&&!rolesChanged)||(rolesChanged&&!current.capabilities.editRoles))return;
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
 private readonly roleState=signal<DefaultsRoles|null>(null);
 readonly view=computed(()=>{
  const active=this.selected(),roles=this.roleState();if(!active||!roles)return null;
  const lang=active.snapshot.locale,zh=lang==='zh-CN',p=active.profile,overview=p.modelOverview;
  const context=overview?.contextWindow===undefined?undefined:{value:overview.contextWindow.toLocaleString(lang),reference:overview.contextSource==='catalog_reference'};
  const maxOutput=overview?.maxOutputTokens===undefined?undefined:{value:overview.maxOutputTokens.toLocaleString(lang),reference:overview.maxOutputSource==='catalog_reference'};
  return {name:p.name,lang,zh,context,maxOutput,ordinaryOutput:overview?.catalogLongDecode!==undefined&&overview.maxOutputSource==='catalog_reference',
   roles:agentRoles.map(key=>({key,label:fullRoleName(lang,key),checked:roles[key],disabled:!active.snapshot.capabilities.editRoles})),
   valid:canonicalBudget(this.budget())!==undefined,
   changed:savedBudget(p)!==canonicalBudget(this.budget())||agentRoles.some(r=>p.roles.includes(r)!==roles[r])};
 });
 open(snapshot:SettingsSnapshot|null,request:SettingsIntent,epoch:number):boolean{
  if(this.selected()||!snapshot||snapshot.scope!==undefined||!snapshot.capabilities.editProfile)return false;
  const edit=matchSettingsIntent(snapshot,request,true);
  if(!edit||edit.kind!=='edit_profile')return false;
  const profile=snapshot.profiles?.find(p=>p.id===edit.profileId&&p.revision===edit.profileRevision);if(!profile||savedBudget(profile)===undefined)return false;
  this.selected.set({snapshot,epoch,profile,requestId:request.requestId});this.budget.set(profile.contextBudget===undefined?'':String(profile.contextBudget));this.roleState.set(roleValues(profile));return true;
 }
 close():boolean{const existed=this.selected()!==null;this.selected.set(null);this.roleState.set(null);this.budget.set('');return existed}
 current(snapshot:SettingsSnapshot|null,epoch:number):boolean{
  const active=this.selected();return !!active&&active.snapshot===snapshot&&active.epoch===epoch;
 }
 setBudget(value:unknown):void{if(this.selected()&&typeof value==='string')this.budget.set(value.slice(0,33))}
 setRole(role:AgentRole,event:Event):void{
  if(!this.selected()?.snapshot.capabilities.editRoles||!agentRoles.includes(role)||!(event.target instanceof HTMLInputElement))return;
  const checked=event.target.checked;
  this.roleState.update(old=>old?{...old,[role]:checked}:old);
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
  if(savedBudget(p)===budget&&agentRoles.every(r=>p.roles.includes(r)===roles[r]))return;
  const raw:NativeDefaultsIntent={...base,command:{kind:'apply_profile_defaults',profileId:p.id,profileRevision:p.revision,contextBudget:budget,roles:{...roles}}};
  const command=matchNativeDefaults(current.snapshot,raw);return command?{...base,command}:undefined;
 }
}
