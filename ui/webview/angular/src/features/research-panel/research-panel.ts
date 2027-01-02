import {ChangeDetectionStrategy,Component,DestroyRef,forwardRef,inject,input,viewChild,type OnInit} from '@angular/core';
import type {CommandEnvelope} from '../../../../src/contracts.js';
import {ResearchComposer,RESEARCH_COMPOSER_HOST} from '../research-composer';
import {ResearchConversation} from '../research-conversation';
import {HandoffCards,HandoffEvidenceStore,HANDOFF_EVIDENCE_PORT,ResearchEvidence} from '../handoff-evidence';
import {GraphRecords} from '../graph-records';
import {ResearchGraph} from '../research-board/research-graph';
import {BoardTaskHistory} from '../research-board/task-history/board-task-history';
import {ArtifactPanel} from '../artifact-panel/artifact-panel';
import {RESEARCH_OWNER_PORT,ResearchPanelOwner,type ResearchOwnerScope} from './research-owner';

/** Each exact owner scope captures its own host facade. When @for replaces the
 * scope, the original facade can never route a stale event into its successor. */
@Component({
 selector:'lit-research-panel-scope',
 standalone:true,
 imports:[ResearchConversation,ResearchComposer,HandoffCards,ResearchEvidence,ArtifactPanel,ResearchGraph,BoardTaskHistory,GraphRecords],
 providers:[{provide:RESEARCH_COMPOSER_HOST,useExisting:forwardRef(()=>ResearchPanelScope)}],
 changeDetection:ChangeDetectionStrategy.OnPush,
 template: `
    <div class="panel-workspace"><section class="panel-conversation">
    @if(owner.board();as board){
      <header class="research-board-header"><span>{{board.title}}</span><lit-graph-records [snapshot]="scope().snapshot" [coordinator]="scope().offer" /><lit-research-evidence /></header>
      <div class="research-board-body">
       <lit-board-task-history [projection]="board" [locale]="scope().snapshot?.locale??'zh-CN'" (selectedTask)="owner.selectBoard(scope().epoch,$event)" />
       <lit-research-graph [projection]="board" [locale]="scope().snapshot?.locale??'zh-CN'" [detailLoader]="owner.detailLoader" (selectedTask)="owner.selectBoard(scope().epoch,$event)" />
      </div>
    }@else{
    @if(scope().offer?.main;as main){
      <button class="coordinator-offer" type="button" (click)="selectCoordinator()">{{main.title??main.name}}</button>
    }
    <lit-research-conversation [snapshot]="scope().snapshot" [coordinator]="scope().coordinator" [history]="scope().history">
     <lit-research-evidence conversation-header-extra />
     <lit-handoff-cards conversation-message-extra />
    </lit-research-conversation>
    @if(scope().snapshot){<lit-research-composer [snapshot]="scope().snapshot"/>}
    }
    </section><lit-artifact-panel [snapshot]="scope().snapshot" /></div>
 `,
 styles:[`:host{display:flex;flex-direction:column;min-width:0;min-height:0;width:100%;height:100%;overflow:hidden}
    .coordinator-offer{align-self:center;max-width:780px;width:calc(100% - 24px);text-align:left;background:transparent;border:0;color:inherit;padding:4px 8px;cursor:pointer;flex:none}
    .coordinator-offer:hover{background:var(--hover,#eee)}.panel-workspace{display:flex;flex:1;min-height:0;min-width:0;width:100%}.panel-conversation{display:flex;flex:1;flex-direction:column;min-width:0;min-height:0}.panel-conversation lit-research-graph{flex:1;min-height:0;min-width:0;width:0}lit-artifact-panel:not([hidden]){flex:none}lit-research-conversation{flex:1;min-height:0}lit-research-composer{flex:none}`],
})
export class ResearchPanelScope{
 readonly scope=input.required<ResearchOwnerScope>();
 protected readonly owner=inject(ResearchPanelOwner);
 private disposed=false;
 private readonly artifacts=viewChild(ArtifactPanel);
 applyArtifactDocument(raw:unknown):Promise<boolean>{return !this.disposed?this.artifacts()?.applyArtifactDocument(raw)??Promise.resolve(false):Promise.resolve(false);}
 constructor(){inject(DestroyRef).onDestroy(()=>this.disposed=true);}
 send(intent:CommandEnvelope):boolean{return !this.disposed&&this.owner.dispatch(this.scope().epoch,intent);}
 selectCoordinator(){const s=this.scope();if(!this.disposed)this.owner.selectCoordinator(s.epoch,s.revision);}
}
@Component({
 selector:'lit-research-panel',
 standalone:true,
 imports:[ResearchPanelScope],
 providers:[ResearchPanelOwner,HandoffEvidenceStore,{provide:HANDOFF_EVIDENCE_PORT,useFactory:()=>{const port=inject(RESEARCH_OWNER_PORT,{optional:true});return {send:(message:import('../handoff-evidence').HandoffEvidenceIntent)=>port?port.send(message):false};}}],
 changeDetection:ChangeDetectionStrategy.OnPush,
 template:`@for(scope of owner.scopes();track scope.epoch){<lit-research-panel-scope [scope]="scope"/>}`,
 styles:[`:host{display:flex;flex-direction:column;min-width:0;min-height:0;width:100%;height:100%;overflow:hidden}`],
})
export class ResearchPanel implements OnInit{
 readonly owner=inject(ResearchPanelOwner);
 private readonly scopePanel=viewChild(ResearchPanelScope);
 applyArtifactDocument(raw:unknown):Promise<boolean>{return this.scopePanel()?.applyArtifactDocument(raw)??Promise.resolve(false);}
 ngOnInit(){this.owner.start();}
 receiveHostMessage(message:unknown):boolean{return this.owner.receive(message);}
}
