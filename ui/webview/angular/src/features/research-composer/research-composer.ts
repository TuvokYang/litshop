import { ChangeDetectionStrategy, Component, ElementRef, HostListener, effect, inject, input, untracked } from '@angular/core';
import { FormsModule, COMPOSITION_BUFFER_MODE } from '@angular/forms';
import type { ResearchSnapshot } from '../../../../src/contracts.js';
import { Icon, IconButton } from '../../shared/icon/icon';
import {CapabilityPopover,type CapabilityScope,type CapabilityProjection} from '../capability-popover/capability-popover';
import { ResearchComposerStore } from './composer-store';

@Component({
  selector:'lit-research-composer',
  standalone:true,
  imports:[FormsModule, Icon, IconButton, CapabilityPopover],
  providers:[ResearchComposerStore,{provide:COMPOSITION_BUFFER_MODE,useValue:true}],
  templateUrl:'./research-composer.html',
  styleUrl:'./research-composer.css',
  changeDetection:ChangeDetectionStrategy.OnPush,
})
export class ResearchComposer {
  readonly snapshot=input<ResearchSnapshot|null>(null);
  readonly capabilityScope=input<CapabilityScope|null>(null);
  readonly capabilityProjection=input<CapabilityProjection>();
  readonly store=inject(ResearchComposerStore);
  private readonly element=inject<ElementRef<HTMLElement>>(ElementRef);
  constructor(){effect(()=>{const shown=this.snapshot();untracked(()=>this.store.setSnapshot(shown));});}
  // DOM-only disclosure behavior: display, focus and dismissal. The service
  // owns the actual menu state, every edit and every host intent.
  @HostListener('document:pointerdown',['$event'])
  dismissOutside(event:PointerEvent):void{
    const panel=this.store.view()?.panel;if(!panel)return;
    const root=this.element.nativeElement,target=event.target;
    const trigger=root.querySelector<HTMLButtonElement>(`[data-panel-trigger="${panel}"]`),popup=trigger?.closest('[data-composer-disclosure]')?.querySelector('.popup');
    if(target instanceof Node&&(trigger?.contains(target)||popup?.contains(target)))return;
    this.store.closePanel();
  }
  @HostListener('document:keydown',['$event'])
  dismissEscape(event:KeyboardEvent):void{
    const panel=this.store.view()?.panel;
    if(!panel||event.key!=='Escape'||event.defaultPrevented||event.isComposing||event.keyCode===229)return;
    const root=this.element.nativeElement,target=event.target;if(!(target instanceof Node))return;
    const trigger=root.querySelector<HTMLButtonElement>(`[data-panel-trigger="${panel}"]`),popup=trigger?.closest('[data-composer-disclosure]')?.querySelector('.popup');
    const inDisclosure=trigger?.contains(target)||popup?.contains(target),input=root.querySelector('textarea');
    if(!inDisclosure&&target!==input)return;
    event.preventDefault();event.stopPropagation();this.store.closePanel();
    if(inDisclosure&&trigger&&!trigger.disabled&&trigger.isConnected)trigger.focus({preventScroll:true});
  }
}
