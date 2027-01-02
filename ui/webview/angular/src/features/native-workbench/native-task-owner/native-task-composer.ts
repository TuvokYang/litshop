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
  const target=event.target,root=this.root.nativeElement;if(!(target instanceof Node)||!this.owner)return;
  if(this.owner.view().usageOpen&&!root.querySelector('[data-native-usage]')?.contains(target))this.owner.closeUsage();
  const open=this.owner.view().configOpen;
  if(open&&!root.querySelector(`[data-native-config="${open}"]`)?.contains(target))this.owner.closeConfiguration();
 }
 @HostListener('document:keydown',['$event']) onDisclosureKey(event:KeyboardEvent):void{
  if(event.isComposing||event.keyCode===229||event.defaultPrevented||!this.owner||!(event.target instanceof Node))return;
  const root=this.root.nativeElement,target=event.target,input=root.querySelector('textarea'),open=this.owner.view().configOpen;
  if(open){
   const trigger=root.querySelector<HTMLButtonElement>(`[data-config-trigger="${open}"]`),menu=root.querySelector<HTMLElement>(`[data-native-config="${open}"] [role="menu"]`);
   const inside=trigger?.contains(target)||menu?.contains(target);
   if(event.key==='Escape'&&(inside||target===input)){
    event.preventDefault();event.stopPropagation();this.owner.closeConfiguration();
    if(inside&&trigger&&!trigger.disabled&&trigger.isConnected)trigger.focus({preventScroll:true});return;
   }
   if(menu&&inside&&['ArrowDown','ArrowUp','Home','End'].includes(event.key)){
    const items=[...menu.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];if(!items.length)return;
    const index=items.indexOf(root.ownerDocument.activeElement as HTMLButtonElement);
    const next=event.key==='Home'?0:event.key==='End'?items.length-1:index<0?(event.key==='ArrowDown'?0:items.length-1):(index+(event.key==='ArrowDown'?1:items.length-1))%items.length;
    event.preventDefault();items[next]?.focus({preventScroll:true});return;
   }
  }
  if(event.key==='Escape'&&this.owner.view().usageOpen){
   const trigger=root.querySelector<HTMLButtonElement>('[data-native-usage] button'),popup=root.querySelector<HTMLElement>('[data-native-usage] .usage-popup');
   const inside=trigger?.contains(target)||popup?.contains(target);if(!inside&&target!==input)return;
   event.preventDefault();event.stopPropagation();this.owner.closeUsage();if(inside&&trigger&&!trigger.disabled&&trigger.isConnected)trigger.focus({preventScroll:true});
  }
 }
}
