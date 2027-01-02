import {computed,Injectable,signal} from '@angular/core';
import {matchSettingsIntent,nativeMcpAllows,type NativeMcpAction,type SettingsCommand,type SettingsIntent,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';
type Opened={snapshot:SettingsSnapshot;epoch:number};
type McpCommand=Extract<SettingsCommand,{kind:'open_mcp_new'|'open_mcp_row'|'open_mcp_manager'}>;
@Injectable()
export class NativeMcpManagerStore{
 private readonly opened=signal<Opened|null>(null);
 readonly view=computed(()=>{
  const owner=this.opened(),panel=owner?.snapshot.nativeMcpPanel;if(!owner||!panel)return null;
  const en=owner.snapshot.locale==='en-US';
  const labels:Record<NativeMcpAction,string>={edit:en?'Edit':'编辑',reconnect:en?'Connect / reconnect':'连接 / 重连',delete:en?'Delete':'删除',inspect:en?'Open':'查看',disconnect:en?'Disconnect':'断开'};
  const status={saved:en?'Saved':'已保存',ready:en?'Ready (local)':'就绪（本机）',busy:en?'Busy':'忙碌',revoked:en?'Revoked':'已撤销'};
  const actions=(kind:'preset'|'connection')=>kind==='preset'?(['edit','reconnect','delete'] as const):(['inspect','disconnect'] as const);
  const rows=panel.rows.map(row=>({alias:row.alias,name:row.name,kind:row.kind,status:status[row.status],buttons:actions(row.kind).filter(a=>nativeMcpAllows(row,a)).map(a=>({action:a,label:labels[a]}))}));
  return {en,presetsAvailable:panel.presets==='available',presets:rows.filter(r=>r.kind==='preset'),connections:rows.filter(r=>r.kind==='connection')};
 });
 open(snapshot:SettingsSnapshot|null,intent:SettingsIntent,epoch:number):boolean{
  if(this.opened()||!snapshot?.nativeMcpPanel||matchSettingsIntent(snapshot,intent,true,true)?.kind!=='open_mcp_manager')return false;
  this.opened.set({snapshot,epoch});return true;
 }
 current(snapshot:SettingsSnapshot|null,epoch:number):boolean{const open=this.opened();return !!open&&open.snapshot===snapshot&&open.epoch===epoch}
 close():boolean{const was=this.opened()!==null;this.opened.set(null);return was}
 intent(snapshot:SettingsSnapshot|null,epoch:number,command:McpCommand):SettingsIntent|undefined{
  const open=this.opened();if(!open||!this.current(snapshot,epoch))return;
  const raw:SettingsIntent={version:1,type:'agent.settings.review',viewId:open.snapshot.viewId,expectedRevision:open.snapshot.revision,requestId:crypto.randomUUID(),command};
  const checked=matchSettingsIntent(open.snapshot,raw,true,true);return checked?{...raw,command:checked}:undefined;
 }
}
export type NativeMcpFormCommand=McpCommand;
