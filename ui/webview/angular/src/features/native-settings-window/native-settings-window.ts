import {ChangeDetectionStrategy,Component,DestroyRef,inject,signal,effect,untracked,type OnInit} from '@angular/core';
import {AgentSettingsPanel} from '../agent-settings';
import {NATIVE_SETTINGS_WINDOW_OWNER} from './native-settings-window-owner';
import type {SettingsIntent} from '../../../../src/agent-settings-contract.js';
import {NativeProfileDefaultsStore} from './native-profile-defaults';
import {NativeProfileDefaultsModal} from './native-profile-defaults-modal';
import {NativeGlobalBuiltinStore} from './native-global-builtin';
import {NativeGlobalBuiltinModal} from './native-global-builtin-modal';
import {NativeGlobalRulesStore} from './native-global-rules';
import {NativeGlobalRulesModal} from './native-global-rules-modal';
import {NativeMcpManagerStore,type NativeMcpFormCommand} from './native-mcp-manager';
import {NativeMcpManagerModal} from './native-mcp-manager-modal';

@Component({selector:'lit-native-settings-window',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[AgentSettingsPanel,NativeProfileDefaultsModal,NativeGlobalBuiltinModal,NativeGlobalRulesModal,NativeMcpManagerModal],providers:[NativeProfileDefaultsStore,NativeGlobalBuiltinStore,NativeGlobalRulesStore,NativeMcpManagerStore],templateUrl:'./native-settings-window.html',
 styles:':host{display:flex;flex-direction:column;width:100%;height:100%;min-height:0;background:var(--surface);color:var(--ink)} lit-agent-settings-panel{flex:1;min-height:0;height:auto} .native-settings-window-status{display:grid;flex:1;min-height:0;place-items:center;font-size:13px;color:var(--muted)} .native-settings-window-result{padding:3px 12px;font-size:11px;color:var(--muted);flex-shrink:0;text-align:right}'})
export class NativeSettingsWindow implements OnInit{
 protected readonly owner=inject(NATIVE_SETTINGS_WINDOW_OWNER);
 protected readonly defaults=inject(NativeProfileDefaultsStore);
 protected readonly builtin=inject(NativeGlobalBuiltinStore);
 protected readonly rules=inject(NativeGlobalRulesStore);
 protected readonly mcp=inject(NativeMcpManagerStore);
 protected readonly reviewEpoch=signal(0);
 constructor(){
  inject(DestroyRef).onDestroy(()=>{this.defaults.close();this.builtin.close();this.rules.close();this.mcp.close();this.owner.dispose()});
  effect(()=>{const snapshot=this.owner.snapshot(),epoch=this.owner.epoch();untracked(()=>{if(!this.defaults.current(snapshot,epoch))this.cancelDefaults();if(!this.builtin.current(snapshot,epoch))this.cancelBuiltin();if(!this.rules.current(snapshot,epoch))this.cancelRules();if(!this.mcp.current(snapshot,epoch))this.cancelMcp()})});
 }
 protected nativeIntent(event:{intent:SettingsIntent;activation:Event},epoch:number):void{
  if(epoch!==this.owner.epoch()){this.reviewEpoch.update(n=>n+1);return}
  // The role checkbox edits the same saved-profile draft as the Edit
  // action. Never send a list-level role change to the legacy native Save
  // form; the shared Angular modal owns explicit Apply/Cancel.
  const snapshot=this.owner.snapshot();
  if(this.builtin.current(snapshot,epoch)||this.defaults.current(snapshot,epoch)||this.rules.current(snapshot,epoch)||this.mcp.current(snapshot,epoch)){
    this.reviewEpoch.update(n=>n+1);return;
  }
  if(event.intent.command.kind==='open_mcp_manager'&&snapshot?.nativeMcpPanel){
    if(!this.mcp.open(snapshot,event.intent,epoch))this.reviewEpoch.update(n=>n+1);
  }else if(event.intent.command.kind==='review_global_rules'){
    if(!this.rules.open(snapshot,event.intent,epoch))this.reviewEpoch.update(n=>n+1);
  }else if(event.intent.command.kind==='review_global_builtin'){
    if(!this.builtin.open(snapshot,event.intent,epoch))this.reviewEpoch.update(n=>n+1);
  }else if(event.intent.command.kind==='edit_profile'||event.intent.command.kind==='set_role'){
    if(!this.defaults.open(this.owner.snapshot(),event.intent,epoch))this.reviewEpoch.update(n=>n+1);
  }else if(!this.owner.request(event.intent,event.activation,epoch)&&this.owner.phase()==='ready')this.reviewEpoch.update(n=>n+1);
 }
 protected cancelMcp():void{if(this.mcp.close())this.reviewEpoch.update(n=>n+1)}
 protected mcpRequest(event:{command:NativeMcpFormCommand;activation:Event}):void{
  const epoch=this.owner.epoch(),intent=this.mcp.intent(this.owner.snapshot(),epoch,event.command);if(!intent)return;
  if(this.owner.request(intent,event.activation,epoch))this.mcp.close();
 }
 protected cancelRules():void{if(this.rules.close())this.reviewEpoch.update(n=>n+1)}
 protected applyRules(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.rules.intent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.rules.close();
 }
 protected cancelBuiltin():void{if(this.builtin.close())this.reviewEpoch.update(n=>n+1)}
 protected applyBuiltin(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.builtin.intent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.builtin.close();
 }
 protected cancelDefaults():void{if(this.defaults.close())this.reviewEpoch.update(n=>n+1)}
 protected applyDefaults(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.defaults.intent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.defaults.close();
 }
 protected probeDefaults(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.defaults.probeIntent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.defaults.close();
 }
 protected openFullDefaults(event:Event):void{
  const epoch=this.owner.epoch(),intent=this.defaults.fullEditorIntent(this.owner.snapshot(),epoch);if(!intent)return;
  if(this.owner.request(intent,event,epoch))this.defaults.close();
 }
 ngOnInit():void{this.owner.start();}
}
