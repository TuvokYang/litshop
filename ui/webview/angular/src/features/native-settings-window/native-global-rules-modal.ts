import {ChangeDetectionStrategy,Component,inject,output} from '@angular/core';
import {ModalComponent} from '../../shared/modal/modal.component';
import {NativeGlobalRulesStore} from './native-global-rules';

@Component({selector:'lit-native-global-rules-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[ModalComponent],templateUrl:'./native-global-rules-modal.html',
 styles:':host{display:contents}.rules-form{display:grid;gap:10px;font-size:13px;color:var(--ink)} .rules-row{display:grid;gap:4px}.rules-row-header{display:flex;align-items:center;justify-content:space-between;gap:8px}.rules-row textarea{box-sizing:border-box;width:100%;min-height:64px;resize:vertical;font:inherit;color:inherit;background:var(--surface);border:1px solid var(--border);padding:6px;border-radius:4px}.rules-row small,.rules-note{font-size:11px;color:var(--muted)}.rules-actions{display:flex;gap:8px;justify-content:flex-end}.rules-actions button{min-width:66px}'})
export class NativeGlobalRulesModal{
 protected readonly store=inject(NativeGlobalRulesStore);
 readonly applied=output<Event>();readonly dismissed=output<void>();
}
