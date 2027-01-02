import {computed,Injectable,signal} from '@angular/core';
import {matchSettingsIntent,type ResourceRow,type SettingsIntent,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';

export type NativeGlobalBuiltinCommand={kind:'apply_global_builtin';resourceId:string;resourceRevision:number;enabled:boolean};
export type NativeGlobalBuiltinIntent=Omit<SettingsIntent,'command'|'scope'>&{command:NativeGlobalBuiltinCommand};
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
export function matchNativeGlobalBuiltin(snapshot:SettingsSnapshot,raw:unknown):NativeGlobalBuiltinCommand|undefined{
 if(!record(raw)||!exact(raw,['version','type','viewId','expectedRevision','requestId','command'])||
  !record(raw.command)||!exact(raw.command,['kind','resourceId','resourceRevision','enabled'])||raw.command.kind!=='apply_global_builtin')return;
 // This dedicated final wire duplicates none of the generic set_resource
 // authority. Re-use the local native-only exact draft matcher.
 const draft=matchSettingsIntent(snapshot,{...raw,command:{...raw.command,kind:'review_global_builtin'}},true,true);
 if(!draft||draft.kind!=='review_global_builtin')return;
 return {kind:'apply_global_builtin',resourceId:draft.resourceId,resourceRevision:draft.resourceRevision,enabled:draft.enabled};
}
type Opened={snapshot:SettingsSnapshot;epoch:number;row:ResourceRow;requestId:string};
@Injectable()
export class NativeGlobalBuiltinStore{
 private readonly opened=signal<Opened|null>(null);
 readonly enabled=signal(false);
 readonly view=computed(()=>{
  const open=this.opened();if(!open)return null;
  const zh=open.snapshot.locale==='zh-CN';
  return {zh,name:open.row.name,module:open.row.module,enabled:this.enabled(),changed:this.enabled()!==open.row.selected};
 });
 open(snapshot:SettingsSnapshot|null,intent:SettingsIntent,epoch:number):boolean{
  if(this.opened()||!snapshot)return false;
  const command=matchSettingsIntent(snapshot,intent,true,true);
  if(!command||command.kind!=='review_global_builtin')return false;
  const row=snapshot.resources?.find(r=>r.id===command.resourceId&&r.revision===command.resourceRevision);if(!row)return false;
  this.opened.set({snapshot,epoch,row,requestId:intent.requestId});this.enabled.set(command.enabled);return true;
 }
 current(snapshot:SettingsSnapshot|null,epoch:number):boolean{
  const open=this.opened();return !!open&&open.snapshot===snapshot&&open.epoch===epoch;
 }
 close():boolean{const existed=this.opened()!==null;this.opened.set(null);this.enabled.set(false);return existed}
 setEnabled(event:Event):void{if(this.opened()&&event.target instanceof HTMLInputElement)this.enabled.set(event.target.checked)}
 intent(snapshot:SettingsSnapshot|null,epoch:number):NativeGlobalBuiltinIntent|undefined{
  const open=this.opened();if(!open||!this.current(snapshot,epoch))return;
  const raw:NativeGlobalBuiltinIntent={version:1,type:'agent.settings.review',viewId:open.snapshot.viewId,expectedRevision:open.snapshot.revision,requestId:open.requestId,
   command:{kind:'apply_global_builtin',resourceId:open.row.id,resourceRevision:open.row.revision,enabled:this.enabled()}};
  const command=matchNativeGlobalBuiltin(open.snapshot,raw);return command?{...raw,command}:undefined;
 }
}
