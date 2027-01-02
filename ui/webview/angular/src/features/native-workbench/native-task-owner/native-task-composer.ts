import {ChangeDetectionStrategy,Component,ElementRef,HostListener,effect,inject,input,untracked} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {Icon,IconButton} from '../../../shared/icon/icon';
import {CapabilityPopover} from '../../capability-popover/capability-popover';
import type {ResearchSnapshot} from '../../../../../src/contracts.js';
import {NATIVE_TASK_OWNER} from './native-task-owner-service';

@Component({selector:'lit-native-task-composer',standalone:true,imports:[FormsModule,Icon,IconButton,CapabilityPopover],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./native-task-composer.html',styleUrls:['../../research-composer/research-composer.css','./native-task-composer.css']})
export class NativeTaskComposer{
 protected readonly owner=inject(NATIVE_TASK_OWNER,{optional:true});
 readonly retainedSnapshot=input<ResearchSnapshot|null>(null);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef);
 constructor(){effect(()=>{const snapshot=this.retainedSnapshot();untracked(()=>this.owner?.setRetainedResearch(snapshot));});}
 @HostListener('document:pointerdown',['$event']) closeOutside(event:PointerEvent):void{
  if(!(event.target instanceof Element))return;
  const node=event.target,root=this.root.nativeElement;
  if(!root.querySelector('[data-native-usage]')?.contains(node))this.owner?.closeUsage();
  if(!node.closest('[data-native-config]')||!root.contains(node))this.owner?.closeConfiguration();
 }
 @HostListener('document:keydown',['$event']) onDisclosureKey(event:KeyboardEvent):void{
  if(event.isComposing||event.defaultPrevented||!this.owner)return;
  const root=this.root.nativeElement,open=this.owner.view().configOpen;
  if(open){
   const menu=root.querySelector<HTMLElement>('[data-native-config="'+open+'"] [role="menu"]');
   if(event.key==='Escape'){event.preventDefault();event.stopPropagation();this.owner.closeConfiguration();root.querySelector<HTMLElement>('[data-config-trigger="'+open+'"]')?.focus({preventScroll:true});return;}
   if(menu&&event.target instanceof Node&&root.contains(event.target)&&['ArrowDown','ArrowUp','Home','End'].includes(event.key)){
    const items=[...menu.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];if(!items.length)return;
    const index=items.indexOf(root.ownerDocument.activeElement as HTMLButtonElement);
    const next=event.key==='Home'?0:event.key==='End'?items.length-1:index<0?(event.key==='ArrowDown'?0:items.length-1):(index+(event.key==='ArrowDown'?1:items.length-1))%items.length;
    event.preventDefault();items[next]?.focus({preventScroll:true});return;
   }
  }
  if(event.key==='Escape'&&this.owner.view().usageOpen){event.preventDefault();this.owner.closeUsage();root.querySelector<HTMLElement>('[data-native-usage] button')?.focus({preventScroll:true});}
 }
}
