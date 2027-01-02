import { computed, DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import { Subject } from 'rxjs';
import { decodeAgentSettings, matchSettingsIntent, type SettingsIntent, type SettingsSnapshot } from '../../../../src/agent-settings-contract.js';

import {settingsScopeKey} from './settings-presentation';

export type AgentSettingsOwnerMessage =
 | {version:1;type:'agent.settings.snapshot';snapshot:SettingsSnapshot}
 | {version:1;type:'agent.settings.clear'}
 | {version:1;type:'agent.settings.review-ended'};
export interface AgentSettingsOwnerPort {
 send(message:SettingsIntent|{version:1;type:'agent.settings.ready'}):void;
 subscribe(listener:(message:unknown)=>void):()=>void;
}
export const SETTINGS_OWNER=new InjectionToken<AgentSettingsOwnerPort>('Litshop trusted Agent Settings owner');
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);

/** Scoped to a dedicated, explicitly trusted owner panel. No transport
 * discovery, direct persistence, general RPC or fallback permissions. */
@Injectable()
export class AgentSettingsOwner {
 private readonly port=inject(SETTINGS_OWNER,{optional:true});
 private readonly lifetime=inject(DestroyRef);
 private readonly current=signal<SettingsSnapshot|null>(null);
 private readonly epoch=signal(0);
 private readonly reviewEpoch=signal(0);
 private readonly showing=signal(false);
 private readonly pending=signal<SettingsIntent|null>(null);
 private readonly modalClosed=new Subject<void>();
 private started=false;
 private disposed=false;

 readonly connected=!!this.port;
 readonly open=this.showing.asReadonly();
 readonly closed=this.modalClosed.asObservable();
 readonly scopes=computed(()=>[{epoch:this.epoch(),snapshot:this.current(),reviewEpoch:this.reviewEpoch()}]);
 readonly modalText=computed(()=>{
  const english=this.current()?.locale==='en-US';
  return {title:english?'Agent settings':'Agent 配置',closeLabel:english?'Close':'关闭'};
 });
 constructor(){
  this.lifetime.onDestroy(()=>{this.disposed=true;this.current.set(null);this.pending.set(null);this.modalClosed.complete();});
 }
 start():void{
  if(!this.port||this.started||this.disposed)return;
  this.started=true;
  const unsubscribe=this.port.subscribe(raw=>this.receive(raw));this.lifetime.onDestroy(unsubscribe);
  this.port.send({version:1,type:'agent.settings.ready'});
 }
 show():void{if(this.port&&!this.disposed)this.showing.set(true);}
 close():void{
  // Closing the settings UI is not a permission answer, cancellation of a
  // native review, or a save. The owner alone settles outstanding requests.
  if(this.showing()){this.showing.set(false);this.modalClosed.next();}
 }
 private revoke():void{
  this.current.set(null);this.epoch.update(v=>v+1);this.pending.set(null);this.reviewEpoch.update(v=>v+1);
 }
 receive(raw:unknown):boolean{
  if(!this.port||this.disposed||!record(raw)||raw.version!==1)return false;
  const keys=Object.keys(raw);
  if(raw.type==='agent.settings.clear'&&keys.length===2){this.revoke();return true;}
  if(raw.type==='agent.settings.review-ended'&&keys.length===2){
   // Legacy protocol ACK contains no requestId; it must be sent by the
   // same owner in order. It changes only the UI review lock, not data.
   this.pending.set(null);this.reviewEpoch.update(v=>v+1);return true;
  }
  if(raw.type!=='agent.settings.snapshot'||keys.length!==3||!Object.hasOwn(raw,'snapshot'))return false;
  const next=decodeAgentSettings(raw.snapshot,true),old=this.current();
  if(!next){this.revoke();return false;}
  if(old?.viewId===next.viewId&&next.revision<=old.revision)return false;
  // Scope changes retire the mounted controls; routine new catalog view IDs
  // preserve search and expansion, but exact view/revision rejects old actions.
  // Clear always increments the epoch even when the new IDs are reused.
  if(old&&settingsScopeKey(old)!==settingsScopeKey(next))this.epoch.update(v=>v+1);
  this.current.set(next);this.pending.set(null);this.reviewEpoch.update(v=>v+1);
  return true;
 }
 dispatch(intent:SettingsIntent,shownEpoch:number):boolean{
  if(!this.port||this.disposed||!this.showing()||shownEpoch!==this.epoch())return false;
  const snapshot=this.current();
  if(!snapshot||this.pending()||!matchSettingsIntent(snapshot,intent,true))return false;
  // Arm before contacting the embedding owner, including a synchronous ACK
  // or snapshot from an in-process host. An ambiguous delivery is never
  // automatically retried; a later explicit owner snapshot/ACK can settle.
  this.pending.set(intent);
  try{this.port.send(intent);return true;}catch{return false;}
 }
}
