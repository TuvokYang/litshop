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
 @HostListener('document:pointerdown',['$event']) closeOutside(event:PointerEvent):void{if(event.target instanceof Element&&!this.root.nativeElement.querySelector('[data-native-usage]')?.contains(event.target))this.owner?.closeUsage();}
 @HostListener('document:keydown',['$event']) closeEscape(event:KeyboardEvent):void{if(event.key==='Escape'&&!event.isComposing&&this.owner?.view().usageOpen){event.preventDefault();this.owner.closeUsage();this.root.nativeElement.querySelector<HTMLElement>('[data-native-usage] button')?.focus({preventScroll:true});}}
}
