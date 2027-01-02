import { ChangeDetectionStrategy, Component, ElementRef, HostListener, effect, inject, input } from '@angular/core';
import { FormsModule } from '@angular/forms';
import type { ResearchSnapshot } from '../../../../src/contracts.js';
import { Icon, IconButton } from '../../shared/icon/icon';
import { ResearchComposerStore } from './composer-store';

@Component({
  selector:'lit-research-composer',
  standalone:true,
  imports:[FormsModule, Icon, IconButton],
  providers:[ResearchComposerStore],
  templateUrl:'./research-composer.html',
  styleUrl:'./research-composer.css',
  changeDetection:ChangeDetectionStrategy.OnPush,
})
export class ResearchComposer {
  readonly snapshot=input<ResearchSnapshot|null>(null);
  readonly store=inject(ResearchComposerStore);
  private readonly element=inject<ElementRef<HTMLElement>>(ElementRef);
  constructor(){effect(()=>{this.store.setSnapshot(this.snapshot());});}
  // DOM-only disclosure behavior: display, focus and dismissal. The service
  // owns the actual menu state, every edit and every host intent.
  navigateCapabilityTabs(event:KeyboardEvent):void{
    const next=this.store.capabilityKey(event);
    if(next!==null)this.element.nativeElement.querySelector<HTMLElement>('[data-capability-index="'+next+'"]')?.focus({preventScroll:true});
  }
  @HostListener('document:pointerdown',['$event'])
  dismissOutside(event:PointerEvent):void{
    if(!this.store.view()?.panel)return;
    const target=event.target;
    if(target instanceof Element){
      const disclosure=target.closest('[data-composer-disclosure]');
      if(disclosure&&this.element.nativeElement.contains(disclosure))return;
    }
    this.store.closePanel();
  }
  @HostListener('document:keydown',['$event'])
  dismissEscape(event:KeyboardEvent):void{
    const panel=this.store.view()?.panel;
    if(!panel||event.key!=='Escape'||event.isComposing||!this.element.nativeElement.contains(event.target as Node))return;
    event.preventDefault();event.stopPropagation();this.store.closePanel();
    this.element.nativeElement.querySelector<HTMLElement>('[data-panel-trigger="'+panel+'"]')?.focus({preventScroll:true});
  }
}
