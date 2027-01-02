import { ChangeDetectionStrategy, Component, DestroyRef, forwardRef, inject, input, effect, untracked } from '@angular/core';
import type { CommandEnvelope, ResearchSnapshot } from '../../../../src/contracts.js';
import { RESEARCH_COMPOSER_HOST } from '../research-composer';
import { ResearchConversation } from '../research-conversation';
import {HandoffCards,HandoffEvidenceStore,HANDOFF_EVIDENCE_PORT} from '../handoff-evidence';
import {decodeCoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import {BrowserHandoffPort} from './browser-handoff-port';
import {NATIVE_ARTIFACT_OWNER} from '../native-workbench/native-artifact-owner';
import {NativeArtifactDock,NativeArtifactLinks} from '../native-workbench/native-artifact-dock';
import {NativeTaskComposer} from '../native-workbench/native-task-owner';
import { BrowserWorkbenchStore } from './browser-workbench-store';

@Component({
  selector:'lit-browser-research-view',
  standalone:true,
  imports:[ResearchConversation,HandoffCards,NativeTaskComposer,NativeArtifactLinks,NativeArtifactDock],
  providers:[HandoffEvidenceStore,BrowserHandoffPort,{provide:HANDOFF_EVIDENCE_PORT,useExisting:BrowserHandoffPort},{provide:RESEARCH_COMPOSER_HOST,useExisting:forwardRef(()=>BrowserResearchView)}],
  changeDetection:ChangeDetectionStrategy.OnPush,
  template:`<div class="panel-workspace"><section class="panel-conversation"><lit-research-conversation [snapshot]="snapshot()" [coordinator]="coordinator()" [history]="history()"><lit-handoff-cards conversation-message-extra /><lit-native-artifact-links conversation-message-extra [locale]="snapshot()?.locale??'zh-CN'" /></lit-research-conversation><lit-native-task-composer [retainedSnapshot]="snapshot()" /></section><lit-native-artifact-dock [locale]="snapshot()?.locale??'zh-CN'" /></div>`,
  styles:':host{display:flex;flex-direction:column;min-height:0;min-width:0;flex:1;width:100%;height:100%}lit-research-conversation{flex:1;min-height:0}.panel-workspace{display:flex;flex:1;min-height:0;min-width:0;width:100%}.panel-conversation{display:flex;flex:1;flex-direction:column;min-width:0;min-height:0}lit-native-task-composer{flex:none}',
})
export class BrowserResearchView{
  readonly epoch=input.required<number>();
  readonly snapshot=input<ResearchSnapshot|null>(null);
  readonly coordinator=input<unknown>(null);
  readonly history=input<unknown>(null);
  private readonly owner=inject(BrowserWorkbenchStore);
  private readonly handoff=inject(HandoffEvidenceStore);
  private closed=false;
  private readonly artifacts=inject(NATIVE_ARTIFACT_OWNER,{optional:true});
  private readonly artifactMount={};
  constructor(){
    inject(DestroyRef).onDestroy(()=>{this.closed=true;this.artifacts?.unbind(this.artifactMount);});
    effect(()=>{const snapshot=this.snapshot();this.artifacts?.taskSelection();untracked(()=>this.artifacts?.bind(this.artifactMount,snapshot));});
    effect(()=>{const snapshot=this.snapshot(),coordinator=decodeCoordinatorSnapshot(this.coordinator()),history=this.owner.handoffs(),locale=this.owner.locale();untracked(()=>{
      if(coordinator?.main)this.handoff.bindCoordinator(coordinator,locale);
      else if(snapshot)this.handoff.bindSnapshot(snapshot);
      else this.handoff.clear();
      if(history)this.handoff.receive({version:1,type:'research.handoff-history.snapshot',history});
    });});
  }
  send(intent:CommandEnvelope):boolean{return !this.closed&&this.owner.researchIntent(intent,this.epoch());}
}
