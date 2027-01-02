import {TestBed} from '@angular/core/testing';
import {describe,it,expect,vi} from 'vitest';
import {AgentSettingsPanel} from '../agent-settings';
import {NativeSettingsOwner,prepareNativeSettingsOwner,type NativeSettingsBackend} from './native-settings-owner';
import {NativeSettingsModal} from './native-settings-modal';
import type {SettingsSnapshot} from '../../../../src/agent-settings-contract.js';

const snapshot:SettingsSnapshot={version:1,viewId:'a-native-view',revision:1,locale:'en-US',
 capabilities:{editRoles:false,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:false,editProfile:false,deleteProfile:false},
 profiles:[{id:'profile-a',revision:2,name:'Research Profile',enabled:true,roles:['researcher'],model:'gpt-5'}],
 mcpPresets:[{name:'Library',kind:'outbound',state:'saved'},{name:'Library',kind:'outbound',state:'saved'}],
 resources:[{id:'skill-a',revision:1,name:'Academic search',level:'global',module:'skills',selected:true,effective:true,editable:false}],
 ownerRules:[{level:'global',savedRevision:'2',rules:['A factual citation only']}],
};
const clear={version:1,type:'workbench.settings.clear'};
function fixture(){
 let listener:((e:{data:unknown})=>void)|undefined;
 const port={addEventListener:vi.fn((_type:string,fn:typeof listener)=>listener=fn),
  removeEventListener:vi.fn((_type:string,fn:typeof listener)=>{if(listener===fn)listener=undefined;})};
 const win={chrome:{webview:port}} as unknown as Window;Object.defineProperty(win,'top',{value:win});
 const doc={URL:'https://litshop.localhost/browser.html',defaultView:win} as Document;
 let permit=true;
 let resolve!:(data:SettingsSnapshot)=>void;
 const pending=new Promise<SettingsSnapshot>(r=>resolve=r);
 const backend:NativeSettingsBackend={canReadAgentSettings:()=>permit,agentSettings:vi.fn(()=>pending),retireAgentSettingsRead:vi.fn(()=>{permit=false;})};
 const closed=vi.fn(),retired=vi.fn();
 const owner=prepareNativeSettingsOwner(win,doc,backend,{onClosed:closed,onRetired:retired})!;
 return {win,doc,owner,backend,closed,retired,resolve,permit:()=>{permit=true;},emit:(data:unknown)=>listener?.({data}),port};
}
// Actual physical user activation belongs to WebView2. Inject a unit-only
// spy AFTER the negative test at the private trust seam; no public bypass.
const allowUnitActivation=(owner:NativeSettingsOwner)=>vi.spyOn(owner as unknown as {trusted(e:Event):boolean},'trusted').mockReturnValue(true);
const click=()=>new MouseEvent('click');
const settle=async()=>{await Promise.resolve();await Promise.resolve();await Promise.resolve();};
describe('Native read-only Agent settings',()=>{
 it('requires exact native top-frame port, rejects synthetic clicks, and reads only once',async()=>{
  const f=fixture();expect(f.owner).toBeDefined();
  expect(prepareNativeSettingsOwner(f.win,{...f.doc,URL:'https://example.invalid/browser.html'} as Document,f.backend)).toBeUndefined();
  expect(f.owner.show(click())).toBe(false);expect(f.backend.agentSettings).not.toHaveBeenCalled();
  allowUnitActivation(f.owner);
  expect(f.owner.show(click())).toBe(true);expect(f.owner.show(click())).toBe(false);
  expect(f.backend.agentSettings).toHaveBeenCalledTimes(1);
  f.resolve(snapshot);await settle();
  expect(f.owner.snapshot()).toEqual(snapshot);expect(f.owner.loading()).toBe(false);
  f.owner.close();await settle();expect(f.closed).toHaveBeenCalledTimes(1);expect(f.owner.snapshot()).toBeNull();
  f.owner.dispose();expect(f.port.removeEventListener).toHaveBeenCalledTimes(1);
 });
 it('physical clear retires and aborts pending exact read, never reopens on late response or stale close',async()=>{
  const f=fixture();allowUnitActivation(f.owner);expect(f.owner.show(click())).toBe(true);
  const signal=vi.mocked(f.backend.agentSettings).mock.calls[0]![0]!;
  const epoch=f.owner.epoch();
  f.emit({...clear,unexpected:true});expect(f.owner.open()).toBe(true);
  f.emit(clear);expect(signal.aborted).toBe(true);expect(f.retired).toHaveBeenCalledTimes(1);
  f.resolve(snapshot);await settle();expect(f.owner.snapshot()).toBeNull();expect(f.owner.open()).toBe(false);expect(f.owner.show(click())).toBe(false);
  f.owner.close(epoch);expect(f.closed).not.toHaveBeenCalled();
  f.owner.dispose();
 });
 it('close waits for read settlement and native clear suppresses restoration',async()=>{
  const f=fixture();allowUnitActivation(f.owner);f.owner.show(click());f.owner.close();
  expect(f.closed).not.toHaveBeenCalled();expect(f.owner.show(click())).toBe(false);
  f.emit(clear);f.resolve(snapshot);await settle();
  expect(f.closed).not.toHaveBeenCalled();expect(f.retired).toHaveBeenCalledTimes(1);
  f.owner.dispose();
 });
 it('reuses canonical panel but forbids owner write flags and presents saved duplicate MCP presets as text only',async()=>{
  const instance=TestBed.createComponent(AgentSettingsPanel);
  const intents:unknown[]=[];
  instance.componentRef.setInput('ownerChannel',true);
  instance.componentRef.setInput('readOnlyOwner',true);
  instance.componentRef.setInput('message',snapshot);
  instance.componentInstance.intent.subscribe(value=>intents.push(value));await instance.whenStable();
  const host=instance.nativeElement as HTMLElement;
  expect(host.querySelector('.agent-profile-name')?.textContent).toBe('Research Profile');
  expect(host.querySelector('.agent-settings-add')).toBeNull();
  const mcp=Array.from(host.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')).find(b=>b.textContent==='MCP')!;
  mcp.click();await instance.whenStable();
  expect(Array.from(host.querySelectorAll('.agent-resource-row')).map(row=>row.textContent)).toEqual(['LibrarySaved (outbound)','LibrarySaved (outbound)']);
  expect(host.querySelector('.agent-resource-row input')).toBeNull();
  instance.componentRef.setInput('message',{...snapshot,revision:2,capabilities:{...snapshot.capabilities,editProfile:true}});
  await instance.whenStable();
  expect(host.querySelectorAll('.agent-resource-row')).toHaveLength(0);expect(intents).toEqual([]);
 });
 it('renders a shared native modal with no synthetic Apply/Cancel and closes on physical clear',async()=>{
  if(typeof HTMLDialogElement.prototype.showModal!=='function')Object.defineProperty(HTMLDialogElement.prototype,'showModal',{configurable:true,value:function(this:HTMLDialogElement){this.open=true;}});
  if(typeof HTMLDialogElement.prototype.close!=='function')Object.defineProperty(HTMLDialogElement.prototype,'close',{configurable:true,value:function(this:HTMLDialogElement){this.open=false;}});
  const f=fixture();allowUnitActivation(f.owner);
  const instance=TestBed.createComponent(NativeSettingsModal);
  instance.componentRef.setInput('owner',f.owner);
  instance.componentRef.setInput('locale','en-US');f.owner.show(click());await instance.whenStable();
  const host=instance.nativeElement as HTMLElement;
  expect(host.querySelectorAll('dialog[open]')).toHaveLength(1);
  expect(host.textContent).toContain('Loading settings');
  f.resolve(snapshot);await settle();await instance.whenStable();
  expect(host.querySelector('.agent-profile-name')?.textContent).toBe('Research Profile');
  expect(host.querySelector('.lit-modal-apply,.lit-modal-cancel')).toBeNull();
  f.emit(clear);await instance.whenStable();expect(host.querySelector('dialog')).toBeNull();expect(f.closed).not.toHaveBeenCalled();
  f.owner.dispose();
 });
});
