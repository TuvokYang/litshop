import { ChangeDetectionStrategy, Component, effect, inject, input, untracked } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';
import { FormsModule } from '@angular/forms';
import { AgentSettingsStore } from './settings-store';
import { AddAgentModal } from './add-agent-modal';
import { SettingsWholeRows } from './settings-whole-rows';
import { SettingsProfile } from './settings-profile';
import { Icon, IconButton } from '../../shared/icon/icon';
import type { SettingsSnapshot } from '../../../../src/agent-settings-contract.js';

@Component({selector:'lit-agent-settings-panel',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 providers:[AgentSettingsStore],imports:[FormsModule,SettingsProfile,SettingsWholeRows,Icon,IconButton,AddAgentModal],templateUrl:'./agent-settings-panel.html',
 styles:':host{display:block;width:100%;height:100%;min-height:0} .agent-rule-text{white-space:pre-wrap;overflow-wrap:anywhere;min-width:0}'})
export class AgentSettingsPanel {
 protected readonly store=inject(AgentSettingsStore);
 readonly ownerChannel=input(false);
 readonly readOnlyOwner=input(false);
 readonly nativeFormOwner=input(false);
 readonly message=input<SettingsSnapshot|null>(null);
 readonly intent=outputFromObservable(this.store.requests);
 readonly nativeIntent=outputFromObservable(this.store.nativeRequests);
 readonly reviewEpoch=input(0);
 constructor(){effect(()=>{const owner=this.ownerChannel(),readOnly=this.readOnlyOwner(),nativeForm=this.nativeFormOwner(),message=this.message();untracked(()=>{this.store.setOwner(owner,readOnly,nativeForm);if(message)this.store.accept(message);else this.store.clear();});});effect(()=>{this.reviewEpoch();untracked(()=>this.store.reviewEnded());});}
 protected restoreSelect(event:Event,value:string):void{if(event.target instanceof HTMLSelectElement)event.target.value=value;}
 reviewEnded():void{this.store.reviewEnded();}
}
