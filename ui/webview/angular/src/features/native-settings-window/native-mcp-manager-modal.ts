import {ChangeDetectionStrategy,Component,inject,output} from '@angular/core';
import {ModalComponent} from '../../shared/modal/modal.component';
import {NativeMcpManagerStore,type NativeMcpFormCommand} from './native-mcp-manager';

@Component({selector:'lit-native-mcp-manager-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[ModalComponent],template:`
@if(store.view();as vm){
 <lit-modal [open]="true" [title]="vm.en?'MCP connections':'MCP 连接管理'" size="wide"
  [showApply]="false" [showCancel]="false" [closeOnBackdrop]="false" [closeLabel]="vm.en?'Close':'关闭'" (closed)="dismissed.emit()">
  <div class="mcp-manager-body">
   <div class="mcp-manager-actions">
    <button type="button" class="agent-settings-button" (click)="request.emit({command:{kind:'open_mcp_new'},activation:$event})">{{vm.en?'New':'新建'}}</button>
    <button type="button" class="agent-settings-button" (click)="request.emit({command:{kind:'open_mcp_manager'},activation:$event})">{{vm.en?'Advanced / recovery':'高级管理 / 恢复'}}</button>
   </div>
   <small>{{vm.en?'Local snapshot. Connection actions and sensitive fields open their exact native review; nothing is connected, saved or deleted here.':'本机状态快照。连接操作及敏感字段将在原生窗口审核，此处不会直接连接、保存或删除。'}}</small>
   <h3>{{vm.en?'Saved presets':'已保存连接配置'}}</h3>
   @if(!vm.presetsAvailable){<p>{{vm.en?'Saved configuration unavailable':'已保存配置暂不可用'}}</p>}
   @else if(!vm.presets.length){<p>{{vm.en?'No saved configurations':'尚无已保存配置'}}</p>}
   @for(row of vm.presets;track row.alias){
    <div class="mcp-manager-row"><span>{{row.name}}</span><small>{{row.status}}</small><div class="mcp-manager-actions">
    @for(button of row.buttons;track button.action){<button type="button" class="agent-settings-button" (click)="request.emit({command:{kind:'open_mcp_row',row:row.alias,action:button.action},activation:$event})">{{button.label}}</button>}
    </div></div>
   }
   <h3>{{vm.en?'Observed connections':'本机可观察连接'}}</h3>
   @if(!vm.connections.length){<p>{{vm.en?'No connection rows reported':'暂未报告连接条目'}}</p>}
   @for(row of vm.connections;track row.alias){
    <div class="mcp-manager-row"><span>{{row.name}}</span><small>{{row.status}}</small><div class="mcp-manager-actions">
    @for(button of row.buttons;track button.action){<button type="button" class="agent-settings-button" (click)="request.emit({command:{kind:'open_mcp_row',row:row.alias,action:button.action},activation:$event})">{{button.label}}</button>}
    </div></div>
   }
  </div>
 </lit-modal>
}
`,
 styles:':host{display:contents}.mcp-manager-body{display:flex;flex-direction:column;gap:8px;min-width:0;font-size:13px}.mcp-manager-body h3{font-size:13px;margin:8px 0 0;font-weight:500}.mcp-manager-body small,.mcp-manager-body p{color:var(--muted);font-size:12px}.mcp-manager-row{display:flex;align-items:center;gap:8px;min-width:0;flex-wrap:wrap;padding:5px 0}.mcp-manager-row>span{flex:1;min-width:120px;overflow-wrap:anywhere}.mcp-manager-actions{display:flex;gap:6px;flex-wrap:wrap}'})
export class NativeMcpManagerModal{
 protected readonly store=inject(NativeMcpManagerStore);
 readonly request=output<{command:NativeMcpFormCommand;activation:Event}>();
 readonly dismissed=output<void>();
}
