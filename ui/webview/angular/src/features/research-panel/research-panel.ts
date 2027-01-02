import {ChangeDetectionStrategy,Component,DestroyRef,forwardRef,inject,input,type OnInit} from '@angular/core';
import type {CommandEnvelope} from '../../../../src/contracts.js';
import {ResearchComposer,RESEARCH_COMPOSER_HOST} from '../research-composer';
import {ResearchConversation} from '../research-conversation';
import {ResearchPanelOwner,type ResearchOwnerScope} from './research-owner';

/** Each exact owner scope captures its own host facade. When @for replaces the
 * scope, the original facade can never route a stale event into its successor. */
@Component({
 selector:'lit-research-panel-scope',
 standalone:true,
 imports:[ResearchConversation,ResearchComposer],
 providers:[{provide:RESEARCH_COMPOSER_HOST,useExisting:forwardRef(()=>ResearchPanelScope)}],
 changeDetection:ChangeDetectionStrategy.OnPush,
 template: `
    @if(scope().offer?.main;as main){
      <button class="coordinator-offer" type="button" (click)="selectCoordinator()">{{main.title??main.name}}</button>
    }
    <lit-research-conversation [snapshot]="scope().snapshot" [coordinator]="scope().coordinator" [history]="scope().history"/>
    @if(scope().snapshot){<lit-research-composer [snapshot]="scope().snapshot"/>}
 `,
 styles:[`:host{display:flex;flex-direction:column;min-width:0;min-height:0;width:100%;height:100%;overflow:hidden}
    .coordinator-offer{align-self:center;max-width:780px;width:calc(100% - 24px);text-align:left;background:transparent;border:0;color:inherit;padding:4px 8px;cursor:pointer;flex:none}
    .coordinator-offer:hover{background:var(--hover,#eee)}lit-research-conversation{flex:1;min-height:0}lit-research-composer{flex:none}`],
})
export class ResearchPanelScope{
 readonly scope=input.required<ResearchOwnerScope>();
 private readonly owner=inject(ResearchPanelOwner);
 private disposed=false;
 constructor(){inject(DestroyRef).onDestroy(()=>this.disposed=true);}
 send(intent:CommandEnvelope):boolean{return !this.disposed&&this.owner.dispatch(this.scope().epoch,intent);}
 selectCoordinator(){const s=this.scope();if(!this.disposed)this.owner.selectCoordinator(s.epoch,s.revision);}
}
@Component({
 selector:'lit-research-panel',
 standalone:true,
 imports:[ResearchPanelScope],
 providers:[ResearchPanelOwner],
 changeDetection:ChangeDetectionStrategy.OnPush,
 template:`@for(scope of owner.scopes();track scope.epoch){<lit-research-panel-scope [scope]="scope"/>}`,
 styles:[`:host{display:flex;flex-direction:column;min-width:0;min-height:0;width:100%;height:100%;overflow:hidden}`],
})
export class ResearchPanel implements OnInit{
 readonly owner=inject(ResearchPanelOwner);
 ngOnInit(){this.owner.start();}
 receiveHostMessage(message:unknown):boolean{return this.owner.receive(message);}
}
