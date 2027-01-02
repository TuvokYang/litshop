import { computed, signal } from '@angular/core';
import {decodeNativeAgentSettingsReadOnlySnapshot,type SettingsSnapshot} from '../../../../src/agent-settings-contract.js';
import type {BrowserReadHost} from '../../../../src/browser-host.js';

export type NativeSettingsBackend=Pick<BrowserReadHost,'agentSettings'|'canReadAgentSettings'|'retireAgentSettingsRead'>;
export interface NativeSettingsHooks{
 /** A physical clear retires every presentation and the existing read permit.
  * It is NOT a dismissal/restoration request. */
 onRetired?:()=>void;
 /** User dismissal only, once the exact prior read is fully settled.
  * No restoration after a native clear/dispose has superseded it. */
 onClosed?:()=>void;
}
type Session={readonly token:number;readonly abort:AbortController;settled:Promise<void>};
type MessagePort={addEventListener(type:'message',fn:(event:{data:unknown})=>void):void;removeEventListener(type:'message',fn:(event:{data:unknown})=>void):void};
const nativeUrl='https://litshop.localhost/browser.html';
const actualClear=(raw:unknown):boolean=>{
 if(!raw||typeof raw!=='object'||Array.isArray(raw))return false;
 const d=raw as Record<string,unknown>;
 return Object.keys(d).length===2&&Object.hasOwn(d,'version')&&Object.hasOwn(d,'type')&&d.version===1&&d.type==='workbench.settings.clear';
};
/** Owns ONE actual native read-only settings presentation. No SettingsIntent,
 * mutable model configuration, generic RPC or fallback route is available. */
export class NativeSettingsOwner{
 private readonly current=signal<SettingsSnapshot|null>(null);
 private readonly shown=signal(false);
 private readonly waiting=signal(false);
 private session?:Session;
 private closing?:Session;
 private serial=0;
 private disposed=false;
 readonly open=this.shown.asReadonly();
 readonly snapshot=this.current.asReadonly();
 readonly loading=this.waiting.asReadonly();
 private readonly generation=signal(0);
 readonly epoch=this.generation.asReadonly();
 readonly unavailable=computed(()=>!this.waiting()&&!this.current());
 readonly readyLabel=computed(()=>this.current()?.locale==='en-US'?'Agent settings':'Agent 配置');
 private constructor(private readonly backend:NativeSettingsBackend,private readonly hooks:NativeSettingsHooks,private readonly remove:()=>void,
  private readonly trusted:(event:Event)=>boolean){}
 static prepare(win:Window,doc:Document,backend:NativeSettingsBackend,hooks:NativeSettingsHooks={}):NativeSettingsOwner|undefined{
  if(doc.URL!==nativeUrl||win.top!==win||doc.defaultView!==win)return;
  try{
   const port=(win as unknown as {chrome?:{webview?:MessagePort}}).chrome?.webview;
   if(!port||typeof port.addEventListener!=='function'||typeof port.removeEventListener!=='function')return;
   let owner:NativeSettingsOwner|undefined;
   const read=(event:{data:unknown})=>{if(actualClear(event.data))owner?.retire();};
   port.addEventListener('message',read);
   owner=new NativeSettingsOwner(backend,hooks,()=>port.removeEventListener('message',read),
    event=>event instanceof Event&&event.type==='click'&&event.isTrusted===true);
   return owner;
  }catch{return;}
 }
 canRead():boolean{return !this.disposed&&!this.session&&!this.closing&&this.backend.canReadAgentSettings();}
 /** Called ONLY by the accepted actual native menu activation. */
 show(activation:Event):boolean{
  if(!this.trusted(activation)||!this.canRead())return false;
  const session:Session={token:++this.serial,abort:new AbortController(),settled:Promise.resolve()};
  this.session=session;
  this.current.set(null);this.waiting.set(true);this.shown.set(true);this.generation.update(n=>n+1);
  session.settled=this.read(session);
  return true;
 }
 private live(s:Session):boolean{
  return !this.disposed&&this.session===s&&this.shown()&&!s.abort.signal.aborted&&this.backend.canReadAgentSettings();
 }
 private async read(s:Session):Promise<void>{
  try{
   const raw=await this.backend.agentSettings(s.abort.signal);
   if(!this.live(s))return;
   const next=decodeNativeAgentSettingsReadOnlySnapshot(raw);
   // A freshly bound physical read lane restarts its local revision at
   // one. This presentation has one request; the exact session/abort permit
   // rejects old replies without imposing an incorrect cross-lane counter.
   if(next)this.current.set(next);
  }catch{/* show unavailable, never retry or create a fake projection */}
  finally{if(!this.disposed&&this.session===s)this.waiting.set(false);}
 }
 /** Ordinary close cancels pending read; callback waits for actual completion. */
 close(shownEpoch:number=this.epoch()):void{
  if(shownEpoch!==this.epoch()||!this.session||this.disposed)return;
  const s=this.session;
  this.session=undefined;this.closing=s;
  this.clearPresentation();s.abort.abort();
  void s.settled.then(()=>{
   if(this.disposed||this.closing!==s)return;
   this.closing=undefined;this.hooks.onClosed?.();
  });
 }
 private clearPresentation():void{
  this.current.set(null);this.waiting.set(false);this.shown.set(false);this.generation.update(n=>n+1);
 }
 /** Physical owner clear. Abort and retire exact backend permission; no
  * asynchronous read result or stale close event can revive the modal. */
 private retire():void{
  if(this.disposed)return;
  const s=this.session??this.closing;
  this.session=undefined;this.closing=undefined;this.clearPresentation();s?.abort.abort();
  this.backend.retireAgentSettingsRead();
  this.hooks.onRetired?.();
 }
 dispose():void{
  if(this.disposed)return;
  this.disposed=true;
  const s=this.session??this.closing;
  this.session=undefined;this.closing=undefined;this.clearPresentation();s?.abort.abort();
  this.backend.retireAgentSettingsRead();
  try{this.remove()}catch{/* no further callbacks after disposal */}
 }
}
export const prepareNativeSettingsOwner=NativeSettingsOwner.prepare;
