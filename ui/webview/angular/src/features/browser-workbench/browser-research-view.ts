import { ChangeDetectionStrategy, Component, DestroyRef, forwardRef, inject, input } from '@angular/core';
import type { CommandEnvelope, ResearchSnapshot } from '../../../../src/contracts.js';
import { RESEARCH_COMPOSER_HOST } from '../research-composer';
import { ResearchConversation } from '../research-conversation';
import { BrowserWorkbenchStore } from './browser-workbench-store';

@Component({
  selector:'lit-browser-research-view',
  standalone:true,
  imports:[ResearchConversation],
  providers:[{provide:RESEARCH_COMPOSER_HOST,useExisting:forwardRef(()=>BrowserResearchView)}],
  changeDetection:ChangeDetectionStrategy.OnPush,
  template:'<lit-research-conversation [snapshot]="snapshot()" [coordinator]="coordinator()" [history]="history()" />',
  styles:':host{display:flex;min-height:0;min-width:0;flex:1;width:100%;height:100%}lit-research-conversation{flex:1;min-height:0}',
})
export class BrowserResearchView{
  readonly epoch=input.required<number>();
  readonly snapshot=input<ResearchSnapshot|null>(null);
  readonly coordinator=input<unknown>(null);
  readonly history=input<unknown>(null);
  private readonly owner=inject(BrowserWorkbenchStore);
  private closed=false;
  constructor(){inject(DestroyRef).onDestroy(()=>this.closed=true);}
  send(intent:CommandEnvelope):boolean{return !this.closed&&this.owner.researchIntent(intent,this.epoch());}
}
