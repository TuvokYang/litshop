import {Injectable,computed,inject,signal} from '@angular/core';
import {NATIVE_CHROME_OWNER,notificationFocusAfterUpdate as nativeFocusAfterUpdate,type NotificationFocus as NativeFocus} from '../../features/native-workbench/native-chrome-owner';
import {NotificationStore,type InboxFocus} from './notification-store';
import type {NotificationCategory,NotificationSource,NotificationFocus} from '../../../../src/browser-notifications.js';
import type {ChromeLocale} from './menubar-store';
type Focus=InboxFocus|NativeFocus;
@Injectable()
export class NotificationPresenter{
 private readonly local=inject(NotificationStore);
 private readonly native=inject(NATIVE_CHROME_OWNER,{optional:true});
 private readonly nativeFocus=signal<Focus|undefined>(undefined);
 private readonly locale=signal<ChromeLocale>('zh-CN');
 private readonly noneCopy=computed(()=>this.locale()==='en-US'?'Notifications unavailable':'通知暂不可用');
 readonly focusRequest=computed<Focus|undefined>(()=>this.native?this.nativeFocus():this.local.focusRequest());
 readonly view=computed(()=>{
  const native=this.native?.notifications(),copy=this.local.copy();
  if(native)return {...native,copy,icon:native.muted?'icons/bell-off.svg':'icons/bell.svg',label:native.available?copy.title:this.noneCopy(),rows:native.history};
  return {available:true,pending:false,open:this.local.open(),muted:this.local.muted(),badge:this.local.badge(),icon:this.local.icon(),label:copy.title,copy,rows:this.local.rows(),transient:this.local.transient()};
 });
 setLocale(locale:ChromeLocale){this.locale.set(locale);this.local.setLocale(locale);}
 record(category:NotificationCategory,source:NotificationSource,time?:number,focused?:Focus):boolean{
  if(this.native)return false;
  return this.local.record(category,source,time,this.browserFocus(focused));
 }
 dismissTransient(){if(!this.native)this.local.dismissTransient();}
 private browserFocus(f?:Focus):NotificationFocus|undefined{return f&&f.action!=='bell'&&(f.action!=='remove'||typeof f.id==='number')?f as NotificationFocus:undefined;}
 private correctNativeFocus(previous?:Focus){
  if(!previous||previous.action==='bell')return;
  const rows=this.native?.notifications().history??[];
  this.nativeFocus.set(nativeFocusAfterUpdate(previous as NativeFocus,rows.map(r=>r.id)));
 }
 async toggle(event:Event,restore=false):Promise<void>{
  const before=this.view();
  if(!before.available||before.pending)return;
  if(this.native){if(await this.native.notification({kind:'toggle'},event)&&restore&&!this.native.notifications().open)this.nativeFocus.set({action:'bell'});}
  else if(before.open)this.local.hide(restore);else this.local.show();
 }
 async mute(event:Event):Promise<void>{
  if(this.native){await this.native.notification({kind:'mute'},event);return;}this.local.mute();
 }
 async clear(event:Event,focused?:Focus):Promise<void>{
  if(this.native){if(await this.native.notification({kind:'clear'},event))this.correctNativeFocus(focused);return;}this.local.clear(this.browserFocus(focused));
 }
 async remove(id:string|number,event:Event,focused?:Focus):Promise<void>{
  if(this.native){if(typeof id==='string'&&await this.native.notification({kind:'remove',id},event))this.correctNativeFocus(focused);return;}
  if(typeof id==='number')this.local.remove(id,this.browserFocus(focused));
 }
 focusedId(raw:string):string|number|undefined{return this.view().rows.find(r=>String(r.id)===raw)?.id;}
}
