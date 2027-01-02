import {afterRenderEffect, ChangeDetectionStrategy, Component, effect, ElementRef, inject, input, output, untracked} from '@angular/core';
import {MenubarStore,type ChromeLocale,type MenuAction,type MenuAvailability} from './menubar-store.js';

@Component({
 selector:'lit-workbench-menubar',standalone:true,providers:[MenubarStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./workbench-menubar.html',
 host:{'class':'browser-app-menu','role':'menubar','(document:pointerdown)':'outside($event)','(document:keydown)':'escape($event)'},
})
export class WorkbenchMenubar{
 readonly locale=input<ChromeLocale>('zh-CN');
 readonly availability=input.required<MenuAvailability>();
 readonly activated=output<MenuAction>();
 protected readonly store=inject(MenubarStore);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 constructor(){
  effect(()=>{const locale=this.locale(),availability=this.availability();untracked(()=>this.store.update(locale,availability,!!this.root.querySelector('.popup')?.contains(this.root.ownerDocument.activeElement)));});
  afterRenderEffect({write:()=>{const f=this.store.focusRequest();if(f)this.root.querySelector<HTMLButtonElement>(f.entry===undefined?`[data-menu="${f.menu}"]`:`[data-menu-entry="${f.menu}:${f.entry}"]`)?.focus({preventScroll:true});}});
 }
 protected triggerKey(e:KeyboardEvent,menu:number){if(!e.isComposing&&this.store.triggerKey(menu,e.key))e.preventDefault();}
 protected itemKey(e:KeyboardEvent,menu:number,index:number){if(!e.isComposing&&this.store.itemKey(menu,index,e.key))e.preventDefault();}
 protected activate(menu:number,index:number){const action=this.store.activate(menu,index,this.availability());if(action)this.activated.emit(action);}
 protected outside(e:PointerEvent){if(e.target instanceof Node&&!this.root.contains(e.target))this.store.close();}
 protected escape(e:KeyboardEvent){if(!e.defaultPrevented&&!e.isComposing&&e.key==='Escape'&&this.store.open()!==undefined){e.preventDefault();this.store.close(true);}}
}
