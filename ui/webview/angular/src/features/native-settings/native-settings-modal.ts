import {ChangeDetectionStrategy,Component,input} from '@angular/core';
import {ModalComponent} from '../../shared/modal';
import {AgentSettingsPanel} from '../agent-settings';
import type {NativeSettingsOwner} from './native-settings-owner';

@Component({selector:'lit-native-settings-modal',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[ModalComponent,AgentSettingsPanel],templateUrl:'./native-settings-modal.html',
 styles:':host{display:contents} lit-agent-settings-panel{height:min(550px,calc(100dvh - 108px));} .native-settings-status{display:grid;place-items:center;min-height:min(250px,calc(100dvh - 130px));font-size:13px;color:var(--muted)}'})
export class NativeSettingsModal{
 readonly owner=input.required<NativeSettingsOwner>();
 readonly centerX=input<number|null>(null);
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
}
