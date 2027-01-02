import {ChangeDetectionStrategy,Component,inject,output} from '@angular/core';
import {ModalComponent} from '../../shared/modal/modal.component';
import {NativeGlobalBuiltinStore} from './native-global-builtin';

@Component({selector:'lit-native-global-builtin-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[ModalComponent],templateUrl:'./native-global-builtin-modal.html',
 styles:':host{display:contents}.builtin-form{display:grid;gap:10px;color:var(--ink);font-size:13px}.builtin-form label{display:flex;align-items:center;gap:8px;overflow-wrap:anywhere}.builtin-form label input{margin:0}.builtin-note{font-size:11px;line-height:1.45;color:var(--muted)}.builtin-actions{display:flex;gap:8px;justify-content:flex-end}.builtin-actions button{min-width:66px}'})
export class NativeGlobalBuiltinModal{
 protected readonly store=inject(NativeGlobalBuiltinStore);
 readonly applied=output<Event>();readonly dismissed=output<void>();
}
