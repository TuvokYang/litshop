import { ChangeDetectionStrategy, Component, inject, input, type OnInit } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';
import { ModalComponent } from '../../shared/modal';
import { AgentSettingsOwner } from './settings-owner';
import { AgentSettingsPanel } from './agent-settings-panel';

@Component({selector:'lit-agent-settings-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 providers:[AgentSettingsOwner],imports:[ModalComponent,AgentSettingsPanel],templateUrl:'./agent-settings-modal.html',
 styles:':host{display:contents} lit-agent-settings-panel{height:min(590px,calc(100dvh - 108px));}'})
export class AgentSettingsModal implements OnInit{
 protected readonly owner=inject(AgentSettingsOwner);
 readonly centerX=input<number|null>(null);
 readonly closed=outputFromObservable(this.owner.closed);
 ngOnInit():void{this.owner.start();this.owner.show();}
 show():void{this.owner.show();}
 close():void{this.owner.close();}
 receive(raw:unknown):boolean{return this.owner.receive(raw);}
}
