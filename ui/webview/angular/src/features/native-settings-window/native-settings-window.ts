import {ChangeDetectionStrategy,Component,DestroyRef,inject,type OnInit} from '@angular/core';
import {AgentSettingsPanel} from '../agent-settings';
import {NATIVE_SETTINGS_WINDOW_OWNER} from './native-settings-window-owner';

@Component({selector:'lit-native-settings-window',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[AgentSettingsPanel],templateUrl:'./native-settings-window.html',
 styles:':host{display:block;width:100%;height:100%;min-height:0;background:var(--surface);color:var(--ink)} .native-settings-window-status{display:grid;height:100%;place-items:center;font-size:13px;color:var(--muted)}'})
export class NativeSettingsWindow implements OnInit{
 protected readonly owner=inject(NATIVE_SETTINGS_WINDOW_OWNER);
 constructor(){inject(DestroyRef).onDestroy(()=>this.owner.dispose());}
 ngOnInit():void{this.owner.start();}
}
