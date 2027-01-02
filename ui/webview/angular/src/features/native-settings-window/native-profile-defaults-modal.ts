import {ChangeDetectionStrategy,Component,inject,output} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {ModalComponent} from '../../shared/modal/modal.component';
import {NativeProfileDefaultsStore} from './native-profile-defaults';

@Component({selector:'lit-native-profile-defaults-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[FormsModule,ModalComponent],templateUrl:'./native-profile-defaults-modal.html',
 styles:`
 :host{display:contents}
 .defaults-form{display:grid;gap:12px;color:var(--ink);font-size:13px}
 .defaults-name{font-size:14px;overflow-wrap:anywhere}
 .defaults-field{display:grid;gap:5px}
 .defaults-input{box-sizing:border-box;width:100%;padding:6px 8px;background:var(--surface);color:var(--ink);border:1px solid var(--line);border-radius:4px;font:inherit}
 .defaults-help,.defaults-reference{font-size:11px;color:var(--muted);line-height:1.45}
 .defaults-metadata{display:flex;align-items:center;justify-content:space-between;gap:10px}
 .defaults-enable,.defaults-timeout{display:flex;align-items:center;gap:6px}
 .defaults-timeout input{width:70px}
 .defaults-enable input{margin:0}
 .defaults-connection{display:flex;flex-wrap:wrap;gap:6px 12px;color:var(--muted);font-size:11px}
 .defaults-model,.defaults-roles{display:grid;gap:6px}
 .defaults-model>div{display:flex;gap:10px;justify-content:space-between;align-items:center}
 .defaults-role-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:5px 14px}
 .defaults-role-grid label{display:flex;align-items:center;gap:6px;min-width:0}
 .defaults-role-grid input{margin:0}
 .defaults-full-editor,.defaults-probe{justify-self:start}
 .defaults-actions{display:flex;align-items:center;justify-content:flex-end;gap:8px}
 .defaults-actions button{min-width:66px}
 `})
export class NativeProfileDefaultsModal{
 protected readonly store=inject(NativeProfileDefaultsStore);
 readonly applied=output<Event>();readonly dismissed=output<void>();readonly fullEditor=output<Event>();readonly probe=output<Event>();
}
