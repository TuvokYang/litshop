/** Explicit native Agent settings owner mount. It shares the original
 * AgentSettingsView; no HTTP route, automatic native discovery, OS launch,
 * approval, path or settings persistence is introduced. A physical owner must
 * supply an origin/frame-validated port and the actual AgentWindow bridge. */
import {AgentSettingsView} from './agent-settings-view.js';
import {decodeNativeAgentSettingsOwnerSnapshot,decodeNativeAgentSettingsReadOnlySnapshot,matchSettingsIntent,type SettingsIntent,type SettingsSnapshot} from './agent-settings-contract.js';
import type {BrowserReadHost} from './browser-host.js';
export {decodeNativeAgentSettingsOwnerSnapshot,decodeNativeAgentSettingsReadOnlySnapshot} from './agent-settings-contract.js';

type OwnerRead=Readonly<{version:1;type:'agent.settings.owner.read';binding:string}>;
type OwnerRequest=Readonly<{version:1;type:'agent.settings.owner.request';binding:string;intent:SettingsIntent}>;
export interface NativeAgentSettingsOwnerPort{
 readonly binding:string;
 post(message:OwnerRead|OwnerRequest):void;
 subscribe(receive:(message:unknown)=>void):()=>void;
}
type SettingsSink={update(snapshot:SettingsSnapshot):boolean;clear():void};
type Pending=Readonly<{viewId:string;requestId:string}>;
const token=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x)&&/[^0]/.test(x);
const revision=(x:unknown):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>0;
const uuid4=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(x);
const record=(x:unknown):x is Record<string,unknown>=>x!==null&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:Record<string,unknown>,keys:readonly string[])=>Object.keys(x).length===keys.length&&keys.every(k=>Object.hasOwn(x,k));

export class NativeAgentSettingsOwnerController{
 private current?:SettingsSnapshot;
 private pending?:Pending;
 private last=0;
 private disposed=false;
 private unsubscribe?:()=>void;
 private readonly binding:string;
 constructor(private readonly port:NativeAgentSettingsOwnerPort,private readonly sink:SettingsSink){
  if(!token(port.binding))throw Error('Native settings owner unavailable');
  this.binding=port.binding;
  this.unsubscribe=port.subscribe(raw=>this.receive(raw));
 }
 read():void{
  if(this.disposed||this.pending)return;
  this.clear();
  // A read asks the actual owner to create a fresh scope-bound projection,
  // not to initialize the config, probe ACP, or change anything.
  try{this.port.post({version:1,type:'agent.settings.owner.read',binding:this.binding});}catch{this.clear();}
 }
 private clear(){this.current=undefined;this.pending=undefined;this.sink.clear();}
 private receive(raw:unknown){
  if(this.disposed||!record(raw)||raw.version!==1||raw.binding!==this.binding)return;
  if(raw.type==='agent.settings.owner.snapshot'&&exact(raw,['version','type','binding','snapshot'])){
   if(record(raw.snapshot)&&revision(raw.snapshot.revision)&&raw.snapshot.revision<=this.last)return;
   const next=decodeNativeAgentSettingsOwnerSnapshot(raw.snapshot);
   if(!next){if(record(raw.snapshot)&&revision(raw.snapshot.revision)&&raw.snapshot.revision>this.last)this.last=raw.snapshot.revision;this.clear();return;}
   if(next.revision<=this.last)return;
   if(!this.sink.update(next)){this.clear();return;}
   this.last=next.revision;this.current=next;this.pending=undefined;return;
  }
  if(raw.type==='agent.settings.owner.clear'&&exact(raw,['version','type','binding','revision'])&&revision(raw.revision)&&raw.revision>=this.last){this.last=raw.revision;this.clear();return;}
  // Admission/return from the existing native form, NOT persistence. Only
  // a later actual snapshot can change the displayed saved role/preferences.
  if(raw.type==='agent.settings.owner.review-ended'&&exact(raw,['version','type','binding','viewId','requestId'])&&
     this.pending&&raw.viewId===this.pending.viewId&&raw.requestId===this.pending.requestId){
   this.pending=undefined;
   // The native owner consumes the exact view before form handoff.
   // Retire all old action controls until a NEW actual snapshot arrives.
   this.current=undefined;this.sink.clear();
  }
 }
 request(raw:unknown):boolean{
  const current=this.current;
  if(this.disposed||!current||this.pending||!record(raw)||!uuid4(raw.requestId))return false;
  const command=matchSettingsIntent(current,raw,true);
  if(!command||!['add_profile','edit_profile','delete_profile','set_role'].includes(command.kind))return false;
  const intent:SettingsIntent={version:1,type:'agent.settings.review',viewId:current.viewId,expectedRevision:current.revision,requestId:raw.requestId,command};
  this.pending={viewId:intent.viewId,requestId:intent.requestId};
  try{this.port.post({version:1,type:'agent.settings.owner.request',binding:this.binding,intent});return true;}
  catch{return false;} // transport uncertainty: retain pending, never retry
 }
 dispose(){
  if(this.disposed)return;
  this.disposed=true;try{this.unsubscribe?.()}finally{this.unsubscribe=undefined;this.clear();}
 }
}
/** Host must already own this exact private root. No default browser or
 * VS Code bootstrap is replaced. The physical owner handles surface retire
 * and native form takeover; detaching here only releases presentation. */
export function mountNativeAgentSettingsOwner(root:HTMLElement,port:NativeAgentSettingsOwnerPort){
 if(!root.hasAttribute('data-litshop-native-settings-owner'))throw Error('Explicit native settings root required');
 let controller:NativeAgentSettingsOwnerController|undefined;
 const view=new AgentSettingsView(root,{send:intent=>{controller?.request(intent)}},true,true);
 try{
  controller=new NativeAgentSettingsOwnerController(port,{update:s=>view.update(s),clear:()=>view.clear()});
  controller.read();
  return {view,dispose:()=>{controller?.dispose();view.dispose()},refresh:()=>controller?.read()};
 }catch(error){controller?.dispose();view.dispose();throw error;}
}

/** Closed actual device-global read-only lane. A physical native owner must
 * supply the bound GET adapter; this component never discovers a URL,
 * opens an editor, sends a SettingsIntent or exposes settings write flags. */
export interface NativeAgentSettingsReadOnlyPort{
 read(signal:AbortSignal):Promise<unknown>;
}
export class NativeAgentSettingsReadOnlyController{
 private current?:AbortController;
 private last=0;
 private disposed=false;
 constructor(private readonly port:NativeAgentSettingsReadOnlyPort,private readonly sink:SettingsSink){}
 async read():Promise<boolean>{
  if(this.disposed)return false;
  this.current?.abort();const current=new AbortController();this.current=current;this.sink.clear();
  const live=()=>!this.disposed&&this.current===current&&!current.signal.aborted;
  try{
   const raw=await this.port.read(current.signal);
   if(!live())return false;
   const next=decodeNativeAgentSettingsReadOnlySnapshot(raw);
   if(!next||next.revision<=this.last){this.sink.clear();return false;}
   if(!this.sink.update(next)){this.sink.clear();return false;}
   this.last=next.revision;return true;
  }catch{if(live())this.sink.clear();return false;}
  finally{if(this.current===current)this.current=undefined;}
 }
 dispose(){
  if(this.disposed)return;
  this.disposed=true;this.current?.abort();this.current=undefined;this.sink.clear();
 }
}
/** Mount the existing canonical modal content only after the caller proves
 * the actual native private main document and its read capability. No
 * second DOM/CSS layout, default preview activation or fake settings. */
export function mountNativeAgentSettingsReadOnly(root:HTMLElement,port:NativeAgentSettingsReadOnlyPort){
 const doc=root.ownerDocument,win=doc.defaultView;
 if(!root.hasAttribute('data-litshop-native-settings-owner')||doc.URL!=='https://litshop.localhost/browser.html'||!win||win.top!==win)
  throw Error('Actual native settings owner required');
 const view=new AgentSettingsView(root,undefined,true);
 const controller=new NativeAgentSettingsReadOnlyController(port,{update:s=>view.update(s),clear:()=>view.clear()});
 const ready=controller.read();
 return {view,ready,refresh:()=>controller.read(),dispose:()=>{controller.dispose();view.dispose()}};
}

/** Bind an already existing canonical modal to the current real native
 * BrowserReadHost. The caller supplies the original trusted menu click
 * and exact owner-lifetime abort signal; no global mount or route guessing.
 * Until a real capability exists, return no mount and issue no GET.
 * Returns admission to presentation only, never permission to edit/save. */
export function mountNativeAgentSettingsFromReadHost(
 dialog:HTMLDialogElement,root:HTMLElement,backend:BrowserReadHost,activation:Event,owner:AbortSignal,
){
 if(activation.type!=='click'||activation.isTrusted!==true||owner.aborted||!backend.canReadAgentSettings())return undefined;
 const doc=root.ownerDocument,win=doc.defaultView;
 if(!root.hasAttribute('data-litshop-native-settings-owner')||doc.URL!=='https://litshop.localhost/browser.html'||!win||win.top!==win)return undefined;
 const current=()=>!owner.aborted&&dialog.open&&dialog.isConnected&&root.isConnected&&dialog.contains(root)&&
  root.ownerDocument===dialog.ownerDocument&&backend.canReadAgentSettings();
 if(!current())return undefined;
 // The existing lower mount checks the exact private top document.
 const mounted=mountNativeAgentSettingsReadOnly(root,{read:async signal=>{
  if(!current()||signal.aborted)throw Error('Native settings view retired');
  const snapshot=await backend.agentSettings(AbortSignal.any([signal,owner]));
  if(!current()||signal.aborted)throw Error('Native settings view retired');
  return snapshot;
 }});
 let disposed=false;
 const dispose=()=>{
  if(disposed)return;
  disposed=true;dialog.removeEventListener('close',dispose);owner.removeEventListener('abort',dispose);
  mounted.dispose();
 };
 dialog.addEventListener('close',dispose,{once:true});owner.addEventListener('abort',dispose,{once:true});
 if(!current())dispose();
 // No automatic polling/retry or additional refresh UI.
 return {ready:mounted.ready,dispose};
}

/** Exact actual top-frame presentation retirement event. This is not a
 * capability, command, generic callback or auto-reopen. The physical
 * host independently clears its real settings read lane before conceal. */
export function connectNativeAgentSettingsClear(win:Window,doc:Document,clear:()=>void):(()=>void)|undefined{
 if(doc.URL!=='https://litshop.localhost/browser.html'||win.top!==win)return;
 try{
  type Port={addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void};
  const port=(win as unknown as {chrome?:{webview?:Port}}).chrome?.webview;
  if(!port||typeof port.addEventListener!=='function'||typeof port.removeEventListener!=='function')return;
  let live=true;
  const receive=(event:{data:unknown})=>{
   const data=event.data;
   if(live&&record(data)&&exact(data,['version','type'])&&data.version===1&&data.type==='workbench.settings.clear')clear();
  };
  port.addEventListener('message',receive);
  return ()=>{if(!live)return;live=false;try{port.removeEventListener('message',receive)}catch{/* actual owner retirement is independent */}};
 }catch{return;}
}
