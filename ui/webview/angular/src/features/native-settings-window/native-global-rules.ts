import {computed,Injectable,signal} from '@angular/core';
import {matchSettingsIntent,validOwnerRuleText,type OwnerRuleLayer,type SettingsIntent,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';
export type NativeGlobalRulesCommand={kind:'apply_global_rules';savedRevision:string;rules:string[]};
export type NativeGlobalRulesIntent=Omit<SettingsIntent,'command'|'scope'>&{command:NativeGlobalRulesCommand};
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[]):boolean=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const same=(a:readonly string[],b:readonly string[])=>a.length===b.length&&a.every((s,i)=>s===b[i]);
export function matchNativeGlobalRules(snapshot:SettingsSnapshot,raw:unknown):NativeGlobalRulesCommand|undefined{
 if(!record(raw)||!exact(raw,['version','type','viewId','expectedRevision','requestId','command'])||
  !record(raw.command)||!exact(raw.command,['kind','savedRevision','rules'])||raw.command.kind!=='apply_global_rules'||
  !Array.isArray(raw.command.rules)||raw.command.rules.length>8||!raw.command.rules.every(validOwnerRuleText))return;
 const draft=matchSettingsIntent(snapshot,{...raw,command:{kind:'review_global_rules',savedRevision:raw.command.savedRevision}},true,true);
 const prior=snapshot.ownerRules?.find(r=>r.level==='global');
 if(!draft||draft.kind!=='review_global_rules'||!prior||same(prior.rules,raw.command.rules))return;
 return {kind:'apply_global_rules',savedRevision:draft.savedRevision,rules:[...raw.command.rules]};
}
type Opened={snapshot:SettingsSnapshot;epoch:number;layer:OwnerRuleLayer;requestId:string};
type DraftRow={id:number;text:string};
@Injectable()
export class NativeGlobalRulesStore{
 private readonly opened=signal<Opened|null>(null);
 private readonly draft=signal<DraftRow[]>([]);
 private nextId=0;
 readonly view=computed(()=>{
  const open=this.opened();if(!open)return null;
  const rows=this.draft(),rules=rows.map(r=>r.text),zh=open.snapshot.locale==='zh-CN';
  return {zh,rows:rows.map(r=>({...r,bytes:new TextEncoder().encode(r.text).length,valid:validOwnerRuleText(r.text)})),
   valid:rules.every(validOwnerRuleText),changed:!same(open.layer.rules,rules),canAdd:rows.length<8};
 });
 open(snapshot:SettingsSnapshot|null,intent:SettingsIntent,epoch:number):boolean{
  if(this.opened()||!snapshot)return false;
  const command=matchSettingsIntent(snapshot,intent,true,true);
  const layer=snapshot.ownerRules?.find(r=>r.level==='global');
  if(!command||command.kind!=='review_global_rules'||!layer)return false;
  this.opened.set({snapshot,epoch,layer,requestId:intent.requestId});this.draft.set(layer.rules.map(text=>({id:++this.nextId,text})));return true;
 }
 current(snapshot:SettingsSnapshot|null,epoch:number):boolean{
  const open=this.opened();return !!open&&open.snapshot===snapshot&&open.epoch===epoch;
 }
 close():boolean{const existed=this.opened()!==null;this.opened.set(null);this.draft.set([]);return existed}
 add():void{if(this.opened()&&this.draft().length<8)this.draft.update(rows=>[...rows,{id:++this.nextId,text:''}])}
 remove(id:number):void{if(this.opened())this.draft.update(rows=>rows.filter(r=>r.id!==id))}
 update(id:number,event:Event):void{
  if(!this.opened()||!(event.target instanceof HTMLTextAreaElement))return;
  const text=event.target.value;this.draft.update(rows=>rows.map(r=>r.id===id?{...r,text}:r));
 }
 intent(snapshot:SettingsSnapshot|null,epoch:number):NativeGlobalRulesIntent|undefined{
  const open=this.opened();if(!open||!this.current(snapshot,epoch))return;
  const raw:NativeGlobalRulesIntent={version:1,type:'agent.settings.review',viewId:open.snapshot.viewId,expectedRevision:open.snapshot.revision,requestId:open.requestId,
   command:{kind:'apply_global_rules',savedRevision:open.layer.savedRevision,rules:this.draft().map(r=>r.text)}};
  const command=matchNativeGlobalRules(open.snapshot,raw);return command?{...raw,command}:undefined;
 }
}
