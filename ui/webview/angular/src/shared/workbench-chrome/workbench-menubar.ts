import {afterRenderEffect, ChangeDetectionStrategy, Component, effect, ElementRef, inject, input, output, untracked} from '@angular/core';
import {NATIVE_CHROME_OWNER,type NativeMenuAvailability} from '../../features/native-workbench/native-chrome-owner';
import {MenubarStore,type ChromeLocale,type MenuAction,type MenuAvailability} from './menubar-store.js';

@Component({
 selector:'lit-workbench-menubar',standalone:true,providers:[MenubarStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./workbench-menubar.html',
 host:{'class':'browser-app-menu','role':'menubar','(document:pointerdown)':'outside($event)','(document:keydown)':'escape($event)'},
})
export class WorkbenchMenubar{
 readonly locale=input<ChromeLocale>('zh-CN');
 readonly availability=input.required<MenuAvailability>();
 readonly nativeAvailability=input<NativeMenuAvailability>();
 private readonly nativeOwner=inject(NATIVE_CHROME_OWNER,{optional:true});
 readonly activated=output<MenuAction>();
 protected readonly store=inject(MenubarStore);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 constructor(){
  effect(()=>{const locale=this.locale(),availability=this.availability(),native=this.nativeAvailability();untracked(()=>this.store.update(locale,availability,!!this.root.querySelector('.popup')?.contains(this.root.ownerDocument.activeElement),native));});
  afterRenderEffect({write:()=>{const f=this.store.focusRequest();if(f)this.root.querySelector<HTMLButtonElement>(f.entry===undefined?`[data-menu="${f.menu}"]`:`[data-menu-entry="${f.menu}:${f.entry}"]`)?.focus({preventScroll:true});}});
 }
 private isSettingsMenu(menu:number):boolean{return !!this.store.menus().find(row=>row.index===menu)?.entries.some(entry=>entry.nativeAction==='agent-settings');}
 protected toggle(menu:number,event?:Event){const opening=this.store.open()!==menu;this.store.toggle(menu);if(opening)this.nativeOwner?.requestMenu(event,this.isSettingsMenu(menu));}
 protected triggerKey(e:KeyboardEvent,menu:number){const old=this.store.open();if(!e.isComposing&&this.store.triggerKey(menu,e.key)){e.preventDefault();if(old===undefined&&this.store.open()!==undefined)this.nativeOwner?.requestMenu(e,this.isSettingsMenu(this.store.open()??menu));}}
 protected itemKey(e:KeyboardEvent,menu:number,index:number){if(!e.isComposing&&this.store.itemKey(menu,index,e.key))e.preventDefault();}
 protected activate(menu:number,index:number,event:Event){const native=this.nativeAvailability();if(native){const action=this.store.activateNative(menu,index,native);if(action)this.nativeOwner?.activate(native,action,event);return;}const action=this.store.activate(menu,index,this.availability());if(action)this.activated.emit(action);}
 protected outside(e:PointerEvent){if(e.target instanceof Node&&!this.root.contains(e.target))this.store.close();}
 protected escape(e:KeyboardEvent){
  if(e.defaultPrevented||e.isComposing||e.keyCode===229||e.key!=='Escape'||this.store.open()===undefined)return;
  // A global Escape originating from another input may dismiss this menu,
  // but must not steal that input's focus, selection, or keyboard event.
  const inside=e.target instanceof Node&&this.root.contains(e.target);
  if(inside)e.preventDefault();
  this.store.close(inside);
 }
}
