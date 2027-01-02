import {computed,InjectionToken,signal} from '@angular/core';
import {connectNativeWorkbenchMenu,WorkbenchMenuDispatcher,type WorkbenchLocale,type WorkbenchMenuAction,type WorkbenchMenuPresentation,type NativeWorkbenchMenuTransport,type NativeWorkbenchMenuHost,type LocalWorkbenchMenuHandlers,type WorkbenchMode} from './native-menu-contract.js';
import {connectNativeWorkbenchNotifications,NativeNotificationInbox,notificationSource,notificationText,type NativeNotificationPort,type NativeNotificationCommand,type NativeWorkbenchNotificationTransport,type NativeSeverity} from './native-notification-contract.js';
import type {MenuAvailability} from '../../../shared/workbench-chrome/menubar-store.js';

/** Current actual desktop menu projection plus optional local aliases used by
 * the old preview-only shared chrome. Sections keep verified native order. */
export interface NativeMenuAvailability{
 readonly revision:number;
 readonly actions:readonly WorkbenchMenuAction[];
 readonly sections:WorkbenchMenuPresentation['sections'];
 /** For unchanged browser-only callers; not a native operation grant. */
 readonly localAvailability:MenuAvailability;
}
export interface WorkbenchNotification{
 readonly id:string;readonly severity:NativeSeverity;readonly source:string;readonly text:string;readonly time:string;
}
export interface NativeChromeNotificationView{
 readonly available:boolean;readonly pending:boolean;readonly open:boolean;readonly muted:boolean;readonly badge?:NativeSeverity;
 readonly history:readonly WorkbenchNotification[];readonly transient?:WorkbenchNotification;
}
export interface NativeChromeHandlers{
 readonly local:LocalWorkbenchMenuHandlers;
 /** Native settings read requires independent actual backend capabilities.
  * Callback must NEVER infer it from menu receipt or the file's existence. */
 readonly settingsReadable:()=>boolean;
 readonly independentCreated:()=>void;
 readonly openSettings?:(event:Event)=>boolean;
 readonly refreshSettingsCapability?:()=>Promise<boolean>;
}
export const NATIVE_CHROME_OWNER=new InjectionToken<NativeChromeOwner|null>('Exact private native chrome owner');
const trusted=(event:Event|undefined):boolean=>event instanceof Event&&event.isTrusted===true;
const unavailable:NativeChromeNotificationView={available:false,pending:false,open:false,muted:false,badge:undefined,history:[]};

/** One physical mount, no browser fallback, no arbitrary external RPC.
 * Keeps both native reducers and transports exactly as validated on the
 * independent native-host branch; Angular signals expose their current state.
 * Owner's existing guarded handlers are still the sole operation authority. */
export class NativeChromeOwner{
 private menu?:NativeWorkbenchMenuTransport;
 private notify?:NativeWorkbenchNotificationTransport;
 private inbox?:NativeNotificationInbox;
 private dispatcher?:WorkbenchMenuDispatcher;
 private handlers?:NativeChromeHandlers;
 private unavailableRead=false;
 private started=false;
 private destroyed=false;
 private menuRevision=signal(0);
 private notifyRevision=signal(0);
 private locale=signal<WorkbenchLocale>('zh-CN');
 private latestMenu?:{availability:NativeMenuAvailability;presentation:WorkbenchMenuPresentation};
 private independent?:object;
 readonly changed=this.menuRevision.asReadonly();
 readonly notifications=computed<NativeChromeNotificationView>(()=>{
  this.notifyRevision();
  const inbox=this.inbox,locale=this.locale();if(!inbox?.available)return {...unavailable,pending:inbox?.pending??false};
  const localize=(entry:NativeNotificationInbox['history'][number]):WorkbenchNotification=>({id:entry.id,severity:entry.severity,source:notificationSource(entry.source,locale),text:notificationText(entry,locale),
   time:entry.time===null?'—':new Date(entry.time).toLocaleString(locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false})});
  const transient=inbox.transient();
  return {available:true,pending:inbox.pending,open:inbox.open,muted:inbox.muted,badge:inbox.badge,history:inbox.history.map(localize),transient:transient?localize(transient):undefined};
 });
 /** Bind before Angular's asynchronous bootstrap to retain the actual host's
  * initial pushed Notify snapshot. Absence remains disabled, never green. */
 static prepare(win:Window,doc:Document):NativeChromeOwner|undefined{
  const owner=new NativeChromeOwner();
  owner.menu=connectNativeWorkbenchMenu(win,doc,()=>owner.menuChanged(),()=>owner.handlers?.independentCreated());
  owner.notify=connectNativeWorkbenchNotifications(win,doc,port=>owner.connectInbox(port),()=>owner.revokeNotify());
  if(!owner.menu&&!owner.notify){owner.dispose();return undefined;}
  return owner;
 }
 private connectInbox(port:NativeNotificationPort):void{
  if(this.destroyed)return;
  if(this.inbox){if(this.started)void this.inbox.refresh();return;}
  this.inbox=new NativeNotificationInbox(port,()=>{if(!this.destroyed)this.notifyRevision.update(n=>n+1);});
  if(this.started)void this.inbox.start();
 }
 private revokeNotify():void{this.inbox?.invalidate();this.notifyRevision.update(n=>n+1);}
 private menuChanged():void{
  this.latestMenu=undefined;this.independent=undefined;this.menuRevision.update(n=>n+1);
 }
 /** Call exactly once after the actual owner handlers are available. */
 start(handlers:NativeChromeHandlers):boolean{
  if(this.started||this.destroyed)return false;
  this.started=true;this.handlers=handlers;
  this.dispatcher=new WorkbenchMenuDispatcher(handlers.local,this.menu as NativeWorkbenchMenuHost|undefined,true,()=>!this.unavailableRead&&handlers.settingsReadable());
  if(this.inbox)void this.inbox.start();
  this.menuChanged();return true;
 }
 setLocale(locale:WorkbenchLocale):void{if(this.locale()!==locale){this.locale.set(locale);this.menuChanged();}}
 /** Explicit top-menu open only. Read request is capability discovery for
  * this exact native owner; it cannot dispatch a menu operation. */
 requestMenu(event?:Event,settingsMenu=false):boolean{
  if(!this.started||this.destroyed||!this.menu)return false;
  this.menuChanged();this.menu.request();
  if(settingsMenu&&trusted(event)&&this.handlers?.refreshSettingsCapability&&!this.handlers.settingsReadable()){void this.handlers.refreshSettingsCapability().then(allowed=>{if(allowed&&!this.destroyed)this.restoreSettingsRead();});}return true;
 }
 /** Prepare the current actual desktop projection. Root may call this on
  * its reactive mode/locale/changed signal. No unknown commands are added. */
 present(mode:WorkbenchMode,locale:WorkbenchLocale=this.locale()):NativeMenuAvailability|undefined{
  if(!this.dispatcher||this.destroyed)return;
  const presentation=this.dispatcher.present(locale,mode);
  const actions=presentation.sections.flatMap(section=>section.groups.flatMap(group=>group.filter(row=>row.enabled).map(row=>row.action)));
  const localActions:MenuAvailability['actions']=actions.flatMap(action=>action==='show-library'?['library' as const]:action==='show-research'?['research' as const]:action==='toggle-inspector'?['inspector' as const]:action==='agent-settings'&&!this.unavailableRead&&this.handlers?.settingsReadable()?['agent-settings' as const]:[]);
  const revision=this.menuRevision(),availability:NativeMenuAvailability=Object.freeze({revision,actions:Object.freeze(actions),sections:presentation.sections,localAvailability:Object.freeze({revision,actions:Object.freeze(localActions)})});
  this.latestMenu={availability,presentation};return availability;
 }
 /** Exact one-use view + actual trusted UI event for native operations. The
  * three harmless local navigation actions retain canonical local behavior.
  * Merely passing a supported action string cannot manufacture authority. */
 activate(view:NativeMenuAvailability,action:WorkbenchMenuAction,event?:Event):boolean{
  const held=this.latestMenu,dispatcher=this.dispatcher;
  if(this.destroyed||!held||held.availability!==view||!dispatcher||!view.actions.includes(action))return false;
  const local=action==='show-library'||action==='show-research'||action==='toggle-inspector';
  if(!local&&!trusted(event))return false;
  this.latestMenu=undefined;this.independent=undefined;
  if(action==='agent-settings'&&dispatcher.consumeNativeSettingsRead(held.presentation)){
   const result=event&&this.handlers?.openSettings?this.handlers.openSettings(event):false;this.menuChanged();return result;
  }
  try{return dispatcher.dispatch(held.presentation,action);}finally{this.menuChanged();}
 }
 /** Explicit request for the real native editor, separately from opening
  * the read-only Angular settings dialog. */
 activateNativeSettingsEditor(view:NativeMenuAvailability,event?:Event):boolean{
  const held=this.latestMenu;if(!trusted(event)||!held||held.availability!==view||!this.dispatcher)return false;
  this.latestMenu=undefined;try{return this.dispatcher.dispatch(held.presentation,'agent-settings');}finally{this.menuChanged();}
 }
 /** Owner permission change (e.g. settings capability retired) invalidates
  * the displayed menu without automatically reopening or dispatching it. */
 invalidateSettingsRead():void{this.unavailableRead=true;this.menuChanged();}
 restoreSettingsRead():void{this.unavailableRead=false;this.menuChanged();}
 presentIndependentCreate(mode:WorkbenchMode):object|undefined{
  this.independent=this.dispatcher?.presentIndependentCreate(mode);return this.independent;
 }
 createIndependent(token:object,event?:Event):boolean{
  if(!trusted(event)||!this.independent||token!==this.independent||!this.dispatcher)return false;
  this.independent=undefined;try{return this.dispatcher.dispatchIndependentCreate(token);}finally{this.menuChanged();}
 }
 /** Existing Notify owner only; no client-side record, timer, optimistic mute
  * or clear. The shared bell uses actual owner acknowledgement/state. */
 async notification(command:NativeNotificationCommand,event?:Event):Promise<boolean>{
  if(this.destroyed||!this.started||!trusted(event)||!this.inbox)return false;
  return this.inbox.command(command);
 }
 dispose():void{
  if(this.destroyed)return;this.destroyed=true;this.latestMenu=undefined;this.independent=undefined;
  this.menu?.dispose();this.inbox?.dispose();this.notify?.dispose();this.notifyRevision.update(n=>n+1);this.menuRevision.update(n=>n+1);
 }
}
export const preparePrivateNativeChromeOwner=NativeChromeOwner.prepare;
