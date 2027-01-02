import { ChangeDetectionStrategy, Component, input, output } from '@angular/core';
import { ModalComponent } from '../../shared/modal';
import type { Action } from './settings-presentation';
export interface AddAgentModalView{
 readonly title:string;readonly cancel:string;readonly rows:readonly {key:string;name:string;status:string;action:Action}[];
}
@Component({selector:'lit-add-agent-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,imports:[ModalComponent],
 template:`
 <lit-modal [open]="true" [title]="view().title" [size]="'compact'" [showApply]="false" [showClose]="false" [cancelLabel]="view().cancel" (openChange)="dismiss.emit()">
  <div class="add-agent-list">
   @for(row of view().rows;track row.key){
    <button class="add-agent-choice" type="button" (click)="select.emit({action:row.action,activation:$event})">
     <span>{{row.name}}</span><small>{{row.status}}</small>
    </button>
   }
  </div>
 </lit-modal>`,
 styles:`:host{display:contents}.add-agent-list{display:flex;flex-direction:column;gap:6px;min-width:0}
 .add-agent-choice{display:flex;align-items:center;justify-content:space-between;gap:12px;text-align:left;min-height:38px;width:100%;padding:8px 10px;border:0;border-radius:4px;color:inherit;background:transparent;font:inherit;cursor:pointer}
 .add-agent-choice:hover,.add-agent-choice:focus-visible{background:var(--agent-hover,var(--vscode-list-hoverBackground,rgba(127,127,127,.10)))}
 .add-agent-choice small{color:var(--muted,#767676);font-size:12px;text-align:right}
 .add-agent-choice span{min-width:0;overflow-wrap:anywhere}`})
export class AddAgentModal{
 readonly view=input.required<AddAgentModalView>();
 readonly dismiss=output<void>();
 readonly select=output<{action:Action;activation:Event}>();
}
