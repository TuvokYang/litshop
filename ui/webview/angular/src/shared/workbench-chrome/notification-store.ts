import {computed, Injectable, signal, type OnDestroy} from '@angular/core';
import {BrowserNotificationInbox,notificationFocusAfterUpdate,notificationSource,notificationText,type NotificationCategory,type NotificationSource,type NotificationFocus} from '../../../../src/browser-notifications.js';
import type {ChromeLocale} from './menubar-store.js';

const accepted=new Set<NotificationCategory>(['library-reload-reset','transport','http-stale','http-unavailable','projection','too-large','invalid-json','unexpected']);
const sources=new Set<NotificationSource>(['workbench','library','research']);
const strings={
 'zh-CN':{title:'通知',history:'通知记录',mute:'不通知',unmute:'恢复通知',clear:'清除全部通知',close:'关闭通知记录',remove:'移除此条通知',empty:'暂无通知'},
 'en-US':{title:'Notifications',history:'Notification history',mute:'Mute notifications',unmute:'Unmute notifications',clear:'Clear all notifications',close:'Close notification history',remove:'Remove notification',empty:'No notifications'},
} as const;
export type InboxFocus=NotificationFocus|{action:'bell'};
/** Owner-local inbox. Uses the old bounded, closed-category reducer; it never
 * stores an arbitrary server error, path, secret, model text, or invented success. */
@Injectable()
export class NotificationStore implements OnDestroy{
 private readonly reducer=new BrowserNotificationInbox();
 private locale=signal<ChromeLocale>('zh-CN');
 private state=signal(this.project());
 private focus=signal<InboxFocus|undefined>(undefined);
 private timer?:ReturnType<typeof setTimeout>;
 private closed=false;
 readonly focusRequest=this.focus.asReadonly();
 readonly open=computed(()=>this.state().open);
 readonly muted=computed(()=>this.state().muted);
 readonly badge=computed(()=>this.state().badge);
 readonly icon=computed(()=>this.muted()?'icons/bell-off.svg':'icons/bell.svg');
 readonly copy=computed(()=>strings[this.locale()]);
 readonly rows=computed(()=>this.state().history.map(entry=>({
  id:entry.id,severity:entry.severity,text:notificationText(entry,this.locale()),source:notificationSource(entry.source,this.locale()),time:new Date(entry.time).toLocaleString(this.locale(),{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}),
 })));
 readonly transient=computed(()=>{const entry=this.state().transient;return entry&&{text:notificationText(entry,this.locale()),severity:entry.severity};});
 setLocale(locale:ChromeLocale):void{this.locale.set(locale);}
 record(category:NotificationCategory,source:NotificationSource,time=Date.now(),focused?:NotificationFocus):boolean{
  if(this.closed||!accepted.has(category)||!sources.has(source)||!Number.isFinite(time)||time<0||time>Date.now()+1000)return false;
  this.reducer.record(category,source,time);this.refresh();
  // A live arrival keeps the existing DOM identity/focus. Only on eviction do
  // we move a focus that still belonged to the removed row.
  if(focused?.action==='remove'&&!this.reducer.history.some(row=>row.id===focused.id))this.restore(focused);
  return true;
 }
 toggle():void{if(this.reducer.open)this.hide(false);else this.show();}
 show():void{this.reducer.show();this.refresh();}
 hide(restore:boolean):void{this.reducer.hide();this.refresh();if(restore)this.focus.set({action:'bell'});}
 mute():void{this.reducer.toggleMuted();this.refresh();}
 dismissTransient():void{this.reducer.dismissTransient();this.refresh();}
 clear(focused?:NotificationFocus):void{this.reducer.clear();this.refresh();this.restore(focused);}
 remove(id:number,focused?:NotificationFocus):void{this.reducer.remove(id);this.refresh();this.restore(focused);}
 private restore(previous?:NotificationFocus):void{this.focus.set(notificationFocusAfterUpdate(previous,this.reducer.history.map(row=>row.id)));}
 private project(){return {history:this.reducer.history,open:this.reducer.open,muted:this.reducer.muted,badge:this.reducer.badge,transient:this.reducer.transient(Date.now())};}
 private refresh():void{
  if(this.timer!==undefined)clearTimeout(this.timer);this.timer=undefined;
  const next=this.project();this.state.set(next);
  if(next.transient&&!this.closed){
   const target=next.transient.time+(next.transient.severity==='error'?20_000:8_000);
   this.timer=setTimeout(()=>this.refresh(),Math.max(0,target-Date.now()));
  }
 }
 ngOnDestroy():void{this.closed=true;if(this.timer!==undefined)clearTimeout(this.timer);}
}
