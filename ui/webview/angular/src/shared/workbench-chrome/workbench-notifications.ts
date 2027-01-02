import {afterRenderEffect, ChangeDetectionStrategy, Component, effect, ElementRef, inject, input} from '@angular/core';
import {Icon,IconButton} from '../icon/icon.js';
import type {NotificationCategory,NotificationFocus,NotificationSource} from '../../../../src/browser-notifications.js';
import type {ChromeLocale} from './menubar-store.js';
import {NotificationStore} from './notification-store.js';
import {NotificationPresenter} from './notification-presenter.js';
import type {NotificationFocus as NativeFocus} from '../../features/native-workbench/native-chrome-owner';

@Component({
 selector:'lit-workbench-notifications',standalone:true,imports:[Icon,IconButton],providers:[NotificationStore,NotificationPresenter],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./workbench-notifications.html',styles:':host{display:contents}',
 host:{'(document:pointerdown)':'outside($event)','(document:keydown)':'escape($event)'},
})
export class WorkbenchNotifications{
 readonly locale=input<ChromeLocale>('zh-CN');
 protected readonly store=inject(NotificationPresenter);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 constructor(){
  effect(()=>this.store.setLocale(this.locale()));
  afterRenderEffect({write:()=>{const f=this.store.focusRequest();if(f){
   const selector=f.action==='bell'?'.browser-notification':f.action==='remove'?`[data-notification-row="${f.id}"]`:`[data-notification-action="${f.action}"]`;
   const node=this.root.querySelector<HTMLButtonElement>(selector);if(node&&!node.disabled)node.focus({preventScroll:true});
  }}});
 }
 /** Use only a normalized actual host event. No demo or synthetic feed. */
 record(category:NotificationCategory,source:NotificationSource,time?:number):boolean{return this.store.record(category,source,time,this.focused());}
 dismissTransient():void{this.store.dismissTransient();}
 protected outside(e:PointerEvent){if(this.store.view().open&&e.target instanceof Node&&!this.root.contains(e.target))void this.store.toggle(e,false);}
 protected escape(e:KeyboardEvent){if(!e.defaultPrevented&&!e.isComposing&&e.key==='Escape'&&this.store.view().open){e.preventDefault();void this.store.toggle(e,true);}}
 protected clear(event:Event):void{void this.store.clear(event,this.focused());}
 protected remove(id:string|number,event:Event):void{void this.store.remove(id,event,this.focused());}
 private focused():NotificationFocus|NativeFocus|undefined{
  const active=this.root.ownerDocument.activeElement;
  if(!(active instanceof HTMLButtonElement)||!this.root.contains(active))return;
  const action=active.dataset.notificationAction;
  if(action==='mute'||action==='clear'||action==='close')return {action};
  if(action==='remove'){
   const index=Array.from(this.root.querySelectorAll('[data-notification-action="remove"]')).indexOf(active),id=this.store.focusedId(active.dataset.notificationRow??'');
   if(index>=0&&typeof id==='string')return {action,id,index};
   if(index>=0&&typeof id==='number')return {action,id,index};
  }
  return;
 }
}
