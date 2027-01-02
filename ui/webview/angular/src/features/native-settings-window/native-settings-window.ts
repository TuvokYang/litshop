import {ChangeDetectionStrategy,Component,DestroyRef,inject,signal,effect,untracked,type OnInit} from '@angular/core';
import {AgentSettingsPanel} from '../agent-settings';
import {NATIVE_SETTINGS_WINDOW_OWNER} from './native-settings-window-owner';
import type {SettingsIntent} from '../../../../src/agent-settings-contract.js';
import {NativeProfileDefaultsStore} from './native-profile-defaults';
import {NativeProfileDefaultsModal} from './native-profile-defaults-modal';

@Component({selector:'lit-native-settings-window',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[AgentSettingsPanel,NativeProfileDefaultsModal],providers:[NativeProfileDefaultsStore],templateUrl:'./native-settings-window.html',
 styles:':host{display:block;width:100%;height:100%;min-height:0;background:var(--surface);color:var(--ink)} .native-settings-window-status{display:grid;height:100%;place-items:center;font-size:13px;color:var(--muted)}'})
export class NativeSettingsWindow implements OnInit{
 protected readonly owner=inject(NATIVE_SETTINGS_WINDOW_OWNER);
 protected readonly defaults=inject(NativeProfileDefaultsStore);
 protected readonly reviewEpoch=signal(0);
 constructor(){
  inject(DestroyRef).onDestroy(()=>{this.defaults.close();this.owner.dispose()});
  effect(()=>{const snapshot=this.owner.snapshot(),epoch=this.owner.epoch();untracked(()=>{if(!this.defaults.current(snapshot,epoch))this.cancelDefaults()})});
 }
 protected nativeIntent(event:{intent:SettingsIntent;activation:Event},epoch:number):void{
  if(epoch!==this.owner.epoch()){this.reviewEpoch.update(n=>n+1);return}
  if(event.intent.command.kind==='edit_profile'){
    if(!this.defaults.open(this.owner.snapshot(),event.intent,epoch))this.reviewEpoch.update(n=>n+1);
  }else if(!this.owner.request(event.intent,event.activation,epoch)&&this.owner.phase()==='ready')this.reviewEpoch.update(n=>n+1);
 }
 protected cancelDefaults():void{if(this.defaults.close())this.reviewEpoch.update(n=>n+1)}
 protected applyDefaults(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.defaults.intent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.defaults.close();
 }
 ngOnInit():void{this.owner.start();}
}
