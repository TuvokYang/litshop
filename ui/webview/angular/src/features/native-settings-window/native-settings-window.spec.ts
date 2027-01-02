import {TestBed} from '@angular/core/testing';
import {afterEach,describe,it,expect,vi} from 'vitest';
import {agentRoles,decodeAgentSettings,decodeNativeAgentSettingsReadOnlySnapshot,decodeNativeAgentSettingsOwnerSnapshot,matchSettingsIntent} from '../../../../src/agent-settings-contract.js';
import {matchNativeDefaults,matchNativeProbe,type NativeDefaultsIntent,type NativeProbeIntent} from './native-profile-defaults';
import {matchNativeGlobalBuiltin,type NativeGlobalBuiltinIntent} from './native-global-builtin';
import {matchNativeGlobalRules,type NativeGlobalRulesIntent} from './native-global-rules';
import type {SettingsSnapshot,SettingsIntent} from '../../../../src/agent-settings-contract.js';
import {NATIVE_SETTINGS_WINDOW_OWNER,NativeSettingsWindowOwner,prepareNativeSettingsWindowOwner,NATIVE_SETTINGS_WINDOW_URL} from './native-settings-window-owner';
import {NativeSettingsWindow} from './native-settings-window';

const id=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
const binding='1'.repeat(64),other='2'.repeat(64);
const initial:SettingsSnapshot={version:1,viewId:id(1),revision:1,locale:'en-US',
 capabilities:{addProfile:true,editProfile:true,deleteProfile:true,editRoles:true,editWorkspacePolicy:false,editResource:false,reviewPending:false},
 profiles:[{id:'saved-profile',revision:3,name:'Experiment profile',enabled:true,roles:['researcher'],model:'gpt-5'}],
 mcpPresets:[{name:'Index',kind:'outbound',state:'saved'},{name:'Index',kind:'outbound',state:'saved'}]};
const ready=(token=binding)=>({version:1,type:'agent.settings.owner.ready',binding:token});
const snapshot=(value:SettingsSnapshot=initial,token=binding)=>({version:1,type:'agent.settings.owner.snapshot',binding:token,snapshot:value});
const clear=(rev=1)=>({version:1,type:'agent.settings.owner.clear',binding,revision:rev});
const ended=(viewId=id(1),requestId=id(2))=>({version:1,type:'agent.settings.owner.review-ended',binding,viewId,requestId});
const defaultsResult=(outcome:'applied'|'rejected'|'uncertain',requestId=id(2),profileRevision=4)=>({version:1,type:'agent.settings.owner.defaults-result',binding,viewId:id(1),requestId,outcome,...(outcome==='applied'?{profileRevision}:{})});
const intent=(s:SettingsSnapshot=initial,requestId=id(2),command:SettingsIntent['command']={kind:'set_role',profileId:'saved-profile',profileRevision:3,role:'writer',enabled:true}):SettingsIntent=>({
 version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,requestId,command});
function fixture(){
 let listener:((e:{data:unknown})=>void)|undefined;const sent:unknown[]=[];
 const port={postMessage:vi.fn((message:unknown)=>sent.push(message)),addEventListener:vi.fn((_type:string,fn:typeof listener)=>listener=fn),
  removeEventListener:vi.fn((_type:string,fn:typeof listener)=>{if(listener===fn)listener=undefined;})};
 const win={chrome:{webview:port}} as unknown as Window;Object.defineProperty(win,'top',{value:win});
 const doc={URL:NATIVE_SETTINGS_WINDOW_URL,defaultView:win} as Document;
 const owner=prepareNativeSettingsWindowOwner(win,doc)!;
 return {owner,win,doc,port,sent,emit:(data:unknown)=>listener?.({data})};
}
const unitActualActivation=(owner:NativeSettingsWindowOwner)=>vi.spyOn(owner as unknown as {trusted(e:Event):boolean},'trusted').mockReturnValue(true);
const click=()=>new MouseEvent('click');
// The jsdom runtime in this workspace lacks native dialog.showModal/close
// (same platform boundary as shared ModalComponent tests). Do not substitute
// native behavior in production. Preserve the actual open-state assertions.
const restoreModalMethods:Array<()=>void>=[];
function supplyDialogPlatform(){
 const prototype=HTMLDialogElement.prototype;
 for(const [name,fn] of [
  ['showModal',function(this:HTMLDialogElement){this.open=true;this.querySelector<HTMLInputElement>('input')?.focus()}],
  ['close',function(this:HTMLDialogElement){this.open=false}],
 ] as const){
  const previous=Object.getOwnPropertyDescriptor(prototype,name);
  if(typeof previous?.value==='function')continue;
  Object.defineProperty(prototype,name,{configurable:true,value:fn});
  restoreModalMethods.push(()=>{if(previous)Object.defineProperty(prototype,name,previous);else Reflect.deleteProperty(prototype,name)});
 }
}
afterEach(()=>{restoreModalMethods.splice(0).reverse().forEach(restore=>restore())});
describe('Dedicated native SettingsWindow exact owner',()=>{
 it('only exact top document binds; first ready before mount produces one read after start, foreign binding ignored',()=>{
  const f=fixture();
  for(const URL of ['https://litshop.localhost/browser.html','https://litshop.localhost/settings/settings.html?q=1','http://127.0.0.1/settings/settings.html'])
   expect(prepareNativeSettingsWindowOwner(f.win,{...f.doc,URL} as Document)).toBeUndefined();
  expect(prepareNativeSettingsWindowOwner({...f.win,top:f.win} as Window,f.doc)).toBeUndefined();
  f.emit({...ready(),unapproved:true});f.emit(ready('0'.repeat(64)));f.emit(ready());
  expect(f.sent).toEqual([]);f.owner.start();f.owner.start();f.emit(ready());f.emit(ready(other));
  expect(f.sent).toEqual([{version:1,type:'agent.settings.owner.read',binding}]);
  f.emit(snapshot(initial,other));expect(f.owner.snapshot()).toBeNull();
  f.emit(snapshot());expect(f.owner.snapshot()).toEqual(initial);expect(f.owner.phase()).toBe('ready');
  f.owner.dispose();expect(f.port.removeEventListener).toHaveBeenCalledTimes(1);
 });
 it('strict native form request, one genuine activation, no optimistic update, matching native end may allow a new actual higher view only',()=>{
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());
  const epoch=f.owner.epoch();expect(f.owner.request(intent(),click(),epoch)).toBe(false);
  unitActualActivation(f.owner);
  expect(f.owner.request(intent(initial,'invalid'),click(),epoch)).toBe(false);
  expect(f.owner.request(intent(initial,id(2),{kind:'set_role',profileId:'saved-profile',profileRevision:4,role:'writer',enabled:true}),click(),epoch)).toBe(false);
  expect(f.owner.request({...intent(),scope:{projectId:'p',generation:1}},click(),epoch)).toBe(false);
  expect(f.owner.request(intent(initial,id(2),{kind:'set_resource',resourceId:'r',resourceRevision:1,level:'global',enabled:true}),click(),epoch)).toBe(false);
  expect(f.owner.request(intent(),click(),epoch)).toBe(true);
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:intent()});
  expect(f.owner.snapshot()).toBeNull();expect(f.owner.phase()).toBe('handoff');
  expect(f.owner.request(intent(),click(),epoch)).toBe(false);
  f.emit(ended(id(1),id(900)));expect(f.owner.phase()).toBe('handoff');
  const fresh={...initial,viewId:id(3),revision:2};
  f.emit(snapshot(fresh));expect(f.owner.snapshot()).toBeNull(); // cannot disarm a pending handoff
  f.emit(ended());expect(f.owner.phase()).toBe('retired');
  f.emit(snapshot());expect(f.owner.snapshot()).toBeNull();
  f.emit(snapshot(fresh));expect(f.owner.snapshot()).toEqual(fresh);
  expect(f.owner.snapshot()?.profiles?.[0]?.roles).toEqual(['researcher']); // nothing was saved merely by ending
  expect(f.owner.request(intent(fresh,id(4)),click(),epoch)).toBe(false);
  expect(f.owner.request(intent(fresh,id(2)),click(),f.owner.epoch())).toBe(false);
  expect(f.owner.request(intent(fresh,id(4)),click(),f.owner.epoch())).toBe(true);
  expect(f.sent).toHaveLength(3);f.owner.dispose();
 });
 it('physical clear is retirement, suppresses stale review/late snapshot and does not re-read',()=>{
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());unitActualActivation(f.owner);
  const epoch=f.owner.epoch();f.owner.request(intent(),click(),epoch);
  f.emit(clear());f.emit(ended());f.emit(snapshot({...initial,viewId:id(3),revision:2}));f.emit(ready(other));
  expect(f.owner.snapshot()).toBeNull();expect(f.owner.phase()).toBe('retired');expect(f.sent).toHaveLength(2);
  f.owner.dispose();
 });
 it('invalid projection and ambiguous request delivery are unavailable, not a rewrite or retry',()=>{
  const f=fixture();f.emit(ready());f.owner.start();
  f.emit(snapshot({...initial,capabilities:{...initial.capabilities,editWorkspacePolicy:true}}));
  expect(f.owner.snapshot()).toBeNull();expect(f.owner.phase()).toBe('unavailable');
  f.emit(snapshot());expect(f.owner.snapshot()).toBeNull();f.owner.dispose();
  const g=fixture();g.emit(ready());g.owner.start();g.emit(snapshot());unitActualActivation(g.owner);
  g.port.postMessage.mockImplementationOnce(()=>{throw Error('uncertain native request');});
  expect(g.owner.request(intent(),click(),g.owner.epoch())).toBe(false);
  expect(g.owner.phase()).toBe('unavailable');g.emit(ended());g.emit(snapshot({...initial,viewId:id(3),revision:2}));
  expect(g.owner.snapshot()).toBeNull();expect(g.port.postMessage).toHaveBeenCalledTimes(2);g.owner.dispose();
 });
 it('actual Angular dedicated panel shows real settings, saved MCP labels and synthetic UI clicks cannot hand off',async()=>{
  const f=fixture();f.emit(ready());
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);await instance.whenStable();
  const root=instance.nativeElement as HTMLElement;
  expect(f.sent).toEqual([{version:1,type:'agent.settings.owner.read',binding}]);
  f.emit(snapshot());await instance.whenStable();
  expect(root.querySelector('.agent-profile-name')?.textContent).toBe('Experiment profile');
  const add=root.querySelector<HTMLButtonElement>('.agent-settings-add')!;expect(add).not.toBeNull();add.click();await instance.whenStable();
  expect(f.sent).toHaveLength(1);expect(add.disabled).toBe(false);
  const details=root.querySelector<HTMLDetailsElement>('details.agent-profile-row')!;
  details.open=true;details.dispatchEvent(new Event('toggle'));await instance.whenStable();
  const writer=root.querySelector<HTMLInputElement>('input[aria-label="Writer"]')!;
  writer.click();await instance.whenStable();expect(writer.checked).toBe(false);expect(f.sent).toHaveLength(1);
  const mcp=Array.from(root.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')).find(b=>b.textContent==='MCP')!;
  mcp.click();await instance.whenStable();
  expect(Array.from(root.querySelectorAll('.agent-resource-row')).map(row=>row.textContent)).toEqual(['IndexSaved (outbound)','IndexSaved (outbound)']);
  expect(root.querySelector('.agent-resource-row input')).toBeNull();
  expect(root.querySelectorAll('dialog')).toHaveLength(0); // actual native AgentWindow supplies its own modal
  f.emit(clear());await instance.whenStable();expect(root.querySelector('lit-agent-settings-panel')).toBeNull();instance.destroy();
 });
 it('bounded native defaults draft permits only actual saved profile, exact local budget/roles and current binding',()=>{
  const roles=Object.fromEntries(agentRoles.map(r=>[r,r==='researcher'||r==='writer'])) as NativeDefaultsIntent['command']['roles'];
  const draft:NativeDefaultsIntent={version:1,type:'agent.settings.review',viewId:initial.viewId,expectedRevision:initial.revision,requestId:id(2),
   command:{kind:'apply_profile_defaults',profileId:'saved-profile',profileRevision:3,contextBudget:'8192',roles}};
  expect(matchNativeDefaults(initial,draft)).toEqual(draft.command);
  for(const budget of ['0','8192k','08192','4294967296',' 8192','8.2','1e3']){
   expect(matchNativeDefaults(initial,{...draft,command:{...draft.command,contextBudget:budget}})).toBeUndefined();
  }
  for(const key of ['maxOutput','contextWindow','provider','baseUrl','program','configChoices','apiKey','approved','save']){
   expect(matchNativeDefaults(initial,{...draft,command:{...draft.command,[key]:true}})).toBeUndefined();
  }
  const {assistant,...incomplete}=roles;
  for(const command of [{...draft.command,roles:incomplete},{...draft.command,roles:{...roles,unknown:true}},
    {...draft.command,profileRevision:4},{...draft.command,profileId:'other'},{...draft.command,contextBudget:'default',roles:{...roles,writer:false}}]){
   expect(matchNativeDefaults(initial,{...draft,command})).toBeUndefined();
  }
  expect(matchNativeDefaults({...initial,capabilities:{...initial.capabilities,editRoles:false}},draft)).toBeUndefined();
  expect(matchNativeDefaults(initial,{...draft,scope:{projectId:'p',generation:1}})).toBeUndefined();
  expect(matchNativeDefaults(initial,{...draft,expectedRevision:2})).toBeUndefined();
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());unitActualActivation(f.owner);
  expect(f.owner.request(draft,click(),f.owner.epoch())).toBe(true);
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:draft});
  expect(f.owner.snapshot()).toBeNull();expect(f.owner.phase()).toBe('applying');
  // No old review-ended, spoofed receipt or premature snapshot is accepted.
  f.emit(ended());f.emit(defaultsResult('applied',id(900)));f.emit(defaultsResult('applied',id(2),5));f.emit(snapshot({...initial,viewId:id(3),revision:2}));
  expect(f.owner.phase()).toBe('applying');expect(f.owner.result()).toBeNull();expect(f.owner.snapshot()).toBeNull();
  f.emit(defaultsResult('applied'));expect(f.owner.phase()).toBe('refreshing');expect(f.owner.result()).toBe('applied');expect(f.owner.snapshot()).toBeNull();
  const actual:SettingsSnapshot={...initial,viewId:id(3),revision:2,profiles:[{...initial.profiles![0]!,revision:4,contextBudget:8192,roles:['researcher','writer']}]};
  f.emit(snapshot(actual));expect(f.owner.snapshot()).toEqual(actual);expect(initial.profiles![0]!.contextBudget).toBeUndefined();
  expect(f.owner.request(draft,click(),f.owner.epoch())).toBe(false);expect(f.sent).toHaveLength(2);f.owner.dispose();
 });
 it('renders a genuine compact defaults dialog, exact local draft, cancel and explicit actual Apply (no optimistic save)',async()=>{
  supplyDialogPlatform();
  const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);
  const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};
  await settle();
  const model={...initial,profiles:[{...initial.profiles![0]!,contextBudget:4096,modelOverview:{source:'catalog_reference' as const,
    model:'gpt-5',contextWindow:128000,contextSource:'catalog_reference' as const,maxOutputTokens:8192,maxOutputSource:'catalog_reference' as const,capabilities:{},priceInfo:[]}}]};
  f.emit(snapshot(model));await settle();
  const root=instance.nativeElement as HTMLElement;
  // TestBed cannot originate isTrusted=true DOM gestures. Inject the same
  // admitted panel event at its public component boundary; actual physical
  // click fence is separately tested above, and the modal controls are real.
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  const edit=(requestId:string)=>intent(model,requestId,{kind:'edit_profile',profileId:'saved-profile',profileRevision:3});
  component.nativeIntent({intent:edit(id(2)),activation:click()},f.owner.epoch());await settle();
  const dialog=root.querySelector<HTMLDialogElement>('dialog')!;expect(dialog.open).toBe(true);
  expect(dialog.textContent).toContain('Model context window');expect(dialog.textContent).toContain('128,000');
  expect(dialog.textContent).toContain('Max output');expect(dialog.textContent).toContain('8,192');
  const field=dialog.querySelector<HTMLInputElement>('.defaults-input')!;expect(field.value).toBe('4096');
  expect(dialog.querySelectorAll('input[type="text"]')).toHaveLength(1);
  expect(dialog.querySelectorAll('.defaults-role-grid input')).toHaveLength(8);
  const button=(title:string)=>Array.from(root.querySelectorAll<HTMLButtonElement>('.defaults-actions button')).find(b=>b.textContent?.trim()===title)!;
  expect(button('Apply').disabled).toBe(true); // unchanged Apply is not a hidden editor launch.
  expect(dialog.querySelector<HTMLButtonElement>('.defaults-full-editor')?.disabled).toBe(false);
  field.value='0';field.dispatchEvent(new Event('input',{bubbles:true}));await settle();expect(button('Apply').disabled).toBe(true);
  expect(dialog.querySelector<HTMLButtonElement>('.defaults-full-editor')?.disabled).toBe(true);
  expect(f.sent).toHaveLength(1);button('Cancel').click();await settle();expect(root.querySelector('dialog')).toBeNull();expect(f.sent).toHaveLength(1);
  component.nativeIntent({intent:edit(id(3)),activation:click()},f.owner.epoch());await settle();
  const renewed=root.querySelector<HTMLInputElement>('.defaults-input')!;expect(renewed.value).toBe('4096');renewed.value='8k';renewed.dispatchEvent(new Event('input',{bubbles:true}));
  const writer=Array.from(root.querySelectorAll<HTMLLabelElement>('.defaults-role-grid label')).find(l=>l.textContent?.trim()==='Writer')!.querySelector<HTMLInputElement>('input')!;
  writer.click();await settle();expect(button('Apply').disabled).toBe(false);button('Apply').click();await settle();
  expect(f.sent).toHaveLength(2);
  expect(f.sent.at(-1)).toMatchObject({version:1,type:'agent.settings.owner.request',binding,intent:{viewId:model.viewId,expectedRevision:1,requestId:id(3),
    command:{kind:'apply_profile_defaults',profileId:'saved-profile',profileRevision:3,contextBudget:'8000',roles:{writer:true,researcher:true,reviewer:false}}}});
  expect(root.querySelector('dialog')).toBeNull();expect(f.owner.snapshot()).toBeNull();expect(f.owner.phase()).toBe('applying');
  expect(model.profiles[0]!.contextBudget).toBe(4096);expect(model.profiles[0]!.roles).toEqual(['researcher']);
  f.emit(defaultsResult('applied',id(3)));await settle();expect(root.querySelector('.native-settings-window-result')?.textContent).toContain('Applied');
  const actual:SettingsSnapshot={...model,viewId:id(4),revision:2,profiles:[{...model.profiles[0]!,revision:4,contextBudget:8000,roles:['researcher','writer']}]};
  f.emit(snapshot(actual));await settle();expect(f.owner.phase()).toBe('ready');expect(f.owner.snapshot()).toEqual(actual);expect(root.querySelector('lit-agent-settings-panel')).not.toBeNull();
  expect(f.sent).toHaveLength(2); // host refresh only, no renderer read or replay.
  instance.destroy();
 });
 it('an exact physical retirement closes the unsent local defaults dialog without replay or persistence',async()=>{
  supplyDialogPlatform();
  const f=fixture();f.emit(ready());
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);await instance.whenStable();f.emit(snapshot());await instance.whenStable();
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  component.nativeIntent({intent:intent(initial,id(2),{kind:'edit_profile',profileId:'saved-profile',profileRevision:3}),activation:click()},f.owner.epoch());
  instance.detectChanges();await instance.whenStable();expect(instance.nativeElement.querySelector('dialog')).not.toBeNull();
  f.emit(clear());instance.detectChanges();await instance.whenStable();instance.detectChanges();
  expect(instance.nativeElement.querySelector('dialog')).toBeNull();expect(f.sent).toHaveLength(1);instance.destroy();
 });

 it('rejected and uncertain exact publication receipts never retry and only refresh actual saved settings',()=>{
  const roles=Object.fromEntries(agentRoles.map(r=>[r,r==='researcher'])) as NativeDefaultsIntent['command']['roles'];
  for(const outcome of ['rejected','uncertain'] as const){
   const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());unitActualActivation(f.owner);
   const draft:NativeDefaultsIntent={version:1,type:'agent.settings.review',viewId:initial.viewId,expectedRevision:1,requestId:id(2),
    command:{kind:'apply_profile_defaults',profileId:'saved-profile',profileRevision:3,contextBudget:'8192',roles}};
   expect(f.owner.request(draft,click(),f.owner.epoch())).toBe(true);
   f.emit({...defaultsResult(outcome),profileRevision:4});expect(f.owner.phase()).toBe('applying');
   f.emit(defaultsResult(outcome));expect(f.owner.result()).toBe(outcome);expect(f.owner.phase()).toBe('refreshing');
   f.emit(defaultsResult('applied'));expect(f.owner.result()).toBe(outcome); // consumed exact receipt
   const actual={...initial,viewId:id(3),revision:2};f.emit(snapshot(actual));expect(f.owner.snapshot()).toEqual(actual);
   expect(f.owner.request(draft,click(),f.owner.epoch())).toBe(false);expect(f.sent).toHaveLength(2);f.owner.dispose();
  }
 });

 it('typed complete metadata Apply allows only changed public name/enabled/actual timeout plus local limit/roles',()=>{
  const current:SettingsSnapshot={...initial,profiles:[{...initial.profiles![0]!,contextBudget:4096,connection:{kind:'custom',timeoutSeconds:180,workingDirectory:'configured',environmentRefCount:2,persistentAuth:true,requireOsIsolation:false,osIsolationAvailable:true}}]};
  const roles=Object.fromEntries(agentRoles.map(r=>[r,r==='researcher'])) as NativeDefaultsIntent['command']['roles'];
  const command={kind:'apply_profile_configuration' as const,profileId:'saved-profile',profileRevision:3,name:'实验模型 "A"',enabled:false,timeoutSeconds:240,contextBudget:'4096',roles};
  const draft:NativeDefaultsIntent={version:1,type:'agent.settings.review',viewId:initial.viewId,expectedRevision:1,requestId:id(2),command};
  expect(matchNativeDefaults(current,draft)).toEqual(command);
  for(const name of ['','C:/secret','\\private','Bearer actual','sk-secret','secret=value','name\u202e'])
   expect(matchNativeDefaults(current,{...draft,command:{...command,name}})).toBeUndefined();
  for(const timeoutSeconds of [0,3601,1.5,'240'])expect(matchNativeDefaults(current,{...draft,command:{...command,timeoutSeconds}})).toBeUndefined();
  for(const key of ['program','args','cwd','provider','model','thinking','apiKey','environmentRefs','configChoices','customPrompt','approved']){
   expect(matchNativeDefaults(current,{...draft,command:{...command,[key]:'private'}})).toBeUndefined();
  }
  expect(matchNativeDefaults(initial,draft)).toBeUndefined(); // missing real timeout metadata
  expect(matchNativeDefaults(current,{...draft,expectedRevision:2})).toBeUndefined();
  const {name,...withoutName}=command;
  expect(matchNativeDefaults(current,{...draft,command:withoutName})).toEqual(withoutName);
  expect(matchNativeDefaults(current,{...draft,command:{...withoutName,enabled:true,timeoutSeconds:180}})).toBeUndefined(); // no-op
 });
 it('complete safe metadata modal uses actual connection fields, explicit advanced separation and typed Apply',async()=>{
  supplyDialogPlatform();
  const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};await settle();
  const profile={...initial.profiles![0]!,contextBudget:4096,thinking:'high',
   connection:{kind:'custom' as const,timeoutSeconds:180,workingDirectory:'configured' as const,environmentRefCount:2,persistentAuth:true,requireOsIsolation:false,osIsolationAvailable:true}};
  const state:SettingsSnapshot={...initial,profiles:[profile]};f.emit(snapshot(state));await settle();
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  component.nativeIntent({intent:intent(state,id(2),{kind:'edit_profile',profileId:profile.id,profileRevision:profile.revision}),activation:click()},f.owner.epoch());await settle();
  const root=instance.nativeElement as HTMLElement,dialog=root.querySelector<HTMLDialogElement>('dialog')!;
  expect(dialog.open).toBe(true);expect(dialog.querySelector('.defaults-connection')?.textContent).toContain('Configured');
  expect(dialog.querySelector('.defaults-connection')?.textContent).toContain('Environment references');expect(dialog.textContent).toContain('gpt-5');
  expect(dialog.textContent).toContain('Thinking');expect(dialog.textContent).not.toContain('API key');
  const name=dialog.querySelector<HTMLInputElement>('.defaults-profile-name')!,timeout=dialog.querySelector<HTMLInputElement>('.defaults-timeout input')!,enabled=dialog.querySelector<HTMLInputElement>('.defaults-enable input')!;
  expect(name.value).toBe(profile.name);expect(timeout.value).toBe('180');expect(enabled.checked).toBe(true);
  const apply=()=>Array.from(root.querySelectorAll<HTMLButtonElement>('.defaults-actions button')).find(b=>b.textContent?.trim()==='Apply')!;
  const advanced=dialog.querySelector<HTMLButtonElement>('.defaults-full-editor')!;
  expect(advanced.disabled).toBe(false);expect(advanced.textContent).toContain('advanced settings');expect(apply().disabled).toBe(true);
  name.value='sk-secret';name.dispatchEvent(new Event('input',{bubbles:true}));await settle();
  expect(apply().disabled).toBe(true);expect(f.sent).toHaveLength(1);
  name.value='实验模型 "A"';name.dispatchEvent(new Event('input',{bubbles:true}));
  timeout.value='3601';timeout.dispatchEvent(new Event('input',{bubbles:true}));await settle();expect(apply().disabled).toBe(true);
  timeout.value='240';timeout.dispatchEvent(new Event('input',{bubbles:true}));enabled.click();await settle();expect(apply().disabled).toBe(false);expect(advanced.disabled).toBe(true);
  apply().click();await settle();expect(root.querySelector('dialog')).toBeNull();expect(f.owner.phase()).toBe('applying');
  expect(f.sent).toHaveLength(2);expect(f.sent.at(-1)).toMatchObject({intent:{command:{kind:'apply_profile_configuration',profileId:profile.id,profileRevision:3,name:'实验模型 "A"',enabled:false,timeoutSeconds:240,contextBudget:'4096',roles:{researcher:true,reviewer:false}}}});
  expect(profile.name).toBe('Experiment profile');expect(profile.enabled).toBe(true);expect(profile.connection.timeoutSeconds).toBe(180);
  f.emit(defaultsResult('applied'));await settle();expect(f.owner.result()).toBe('applied');expect(f.owner.snapshot()).toBeNull();
  const actual:SettingsSnapshot={...state,viewId:id(3),revision:2,profiles:[{...profile,name:'实验模型 "A"',enabled:false,revision:4,connection:{...profile.connection,timeoutSeconds:240}}]};
  f.emit(snapshot(actual));await settle();expect(f.owner.snapshot()).toEqual(actual);expect(f.sent).toHaveLength(2);
  expect(root.querySelector('.agent-profile-name')?.textContent).toBe('实验模型 "A"');instance.destroy();
 });

 it('matches exact Ready probe choices and refuses raw private IDs or unoffered ordinals',()=>{
  const profile={...initial.profiles![0]!,contextBudget:4096,connection:{kind:'custom' as const,timeoutSeconds:180,workingDirectory:'configured' as const,environmentRefCount:0,persistentAuth:false,requireOsIsolation:false,osIsolationAvailable:true},
   probeStatus:'ready' as const,probeChoices:{model:{values:['gpt-5','gpt-5-mini'],selected:2,current:'gpt-5'},thinking:{values:['low','high'],selected:1,current:'low'}}};
  const state:SettingsSnapshot={...initial,profiles:[profile]};
  expect(decodeNativeAgentSettingsOwnerSnapshot(state)).toEqual(state);
  const roles=Object.fromEntries(agentRoles.map(r=>[r,r==='researcher'])) as NativeDefaultsIntent['command']['roles'];
  const command={kind:'apply_profile_configuration' as const,profileId:profile.id,profileRevision:profile.revision,enabled:true,timeoutSeconds:180,contextBudget:'4096',roles,choices:{model:3}};
  const draft:NativeDefaultsIntent={version:1,type:'agent.settings.review',viewId:state.viewId,expectedRevision:state.revision,requestId:id(2),command};
  expect(matchNativeDefaults(state,draft)).toEqual(command);
  for(const choices of [{model:0},{model:2},{model:4},{model:'gpt-5-mini'},{providerId:3},{},{thinking:1}])
    expect(matchNativeDefaults(state,{...draft,command:{...command,choices}})).toBeUndefined();
  for(const probeChoices of [{model:{values:['sk-secret'],selected:1,current:'sk-secret'}},{model:{values:['gpt-5'],selected:2,current:'gpt-5',id:'private'}}]){
    expect(decodeNativeAgentSettingsOwnerSnapshot({...state,profiles:[{...profile,probeChoices}]})).toBeUndefined();
  }
  expect(decodeNativeAgentSettingsOwnerSnapshot({...state,profiles:[{...profile,probeStatus:'failed'}]})).toBeUndefined();
  const probe:NativeProbeIntent={...draft,command:{kind:'review_profile_probe',profileId:profile.id,profileRevision:profile.revision}};
  expect(matchNativeProbe(state,probe)).toEqual(probe.command);
  expect(matchNativeProbe(state,{...probe,command:{...probe.command,approved:true}})).toBeUndefined();
  expect(matchNativeProbe({...state,profiles:[{...profile,enabled:false}]},probe)).toBeUndefined();
 });
 it('actual modal uses real named dropdowns, one Apply sends only opaque changed selections, then waits for result',async()=>{
  supplyDialogPlatform();const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};await settle();
  const profile={...initial.profiles![0]!,contextBudget:4096,connection:{kind:'custom' as const,timeoutSeconds:180,workingDirectory:'configured' as const,environmentRefCount:0,persistentAuth:false,requireOsIsolation:false,osIsolationAvailable:true},
   probeStatus:'ready' as const,probeChoices:{model:{values:['gpt-5','gpt-5-mini'],selected:2,current:'gpt-5'},thinking:{values:['low','high'],selected:1,current:'low'}}};
  const state:SettingsSnapshot={...initial,profiles:[profile]};f.emit(snapshot(state));await settle();
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  component.nativeIntent({intent:intent(state,id(2),{kind:'edit_profile',profileId:profile.id,profileRevision:profile.revision}),activation:click()},f.owner.epoch());await settle();
  const root=instance.nativeElement as HTMLElement;const dialog=root.querySelector<HTMLDialogElement>('dialog')!;expect(dialog.open).toBe(true);
  const selects=dialog.querySelectorAll<HTMLSelectElement>('select');expect(selects).toHaveLength(2);expect(selects[0]!.value).toBe('2');expect(selects[1]!.value).toBe('1');
  expect(Array.from(selects[0]!.options).map(x=>x.textContent)).toEqual(['Default','gpt-5','gpt-5-mini']);
  const probe=dialog.querySelector<HTMLButtonElement>('.defaults-probe')!;expect(probe.disabled).toBe(false);
  selects[0]!.value='3';selects[0]!.dispatchEvent(new Event('change',{bubbles:true}));await settle();expect(probe.disabled).toBe(true);
  const apply=Array.from(root.querySelectorAll<HTMLButtonElement>('.defaults-actions button')).find(b=>b.textContent?.trim()==='Apply')!;
  expect(apply.disabled).toBe(false);apply.click();await settle();
  expect(f.owner.phase()).toBe('applying');expect(profile.probeChoices.model.selected).toBe(2);expect(f.sent).toHaveLength(2);
  expect(f.sent.at(-1)).toMatchObject({intent:{command:{kind:'apply_profile_configuration',profileId:profile.id,profileRevision:3,choices:{model:3}}}});
  expect(JSON.stringify(f.sent.at(-1))).not.toContain('gpt-5');f.emit(defaultsResult('applied'));await settle();
  expect(f.owner.result()).toBe('applied');instance.destroy();
 });
 it('test connection is a native reviewed handoff, not an automatic launch or save',()=>{
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());unitActualActivation(f.owner);
  const probe:NativeProbeIntent={version:1,type:'agent.settings.review',viewId:initial.viewId,expectedRevision:initial.revision,requestId:id(2),command:{kind:'review_profile_probe',profileId:'saved-profile',profileRevision:3}};
  expect(f.owner.request(probe,click(),f.owner.epoch())).toBe(true);expect(f.owner.phase()).toBe('handoff');
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:probe});
  expect(f.owner.snapshot()).toBeNull();f.emit(defaultsResult('applied'));expect(f.owner.phase()).toBe('handoff');f.owner.dispose();
 });

 it('list role changes open one real Angular Apply/Cancel modal, never an old native Save form',async()=>{
  supplyDialogPlatform();const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);
  const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};await settle();
  const otherProfile={...initial.profiles![0]!,id:'other-profile',name:'Other profile',revision:8,roles:['writer' as const],contextBudget:8192};
  const state:SettingsSnapshot={...initial,profiles:[{...initial.profiles![0]!,contextBudget:4096},otherProfile]};
  f.emit(snapshot(state));await settle();
  const root=instance.nativeElement as HTMLElement;
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  const toggle=(requestId:string,revision=3)=>intent(state,requestId,{kind:'set_role',profileId:'saved-profile',profileRevision:revision,role:'writer',enabled:true});
  const invoke=(requestId:string,revision=3,epoch=f.owner.epoch())=>component.nativeIntent({intent:toggle(requestId,revision),activation:click()},epoch);
  // The exact owner boundary rejects stale profile and old physical epoch.
  invoke(id(2),4);await settle();expect(root.querySelector('dialog')).toBeNull();
  invoke(id(3),3,f.owner.epoch()+1);await settle();expect(root.querySelector('dialog')).toBeNull();expect(f.sent).toHaveLength(1);
  invoke(id(4));await settle();
  const dialog=()=>root.querySelector<HTMLDialogElement>('dialog')!;
  const writer=()=>Array.from(dialog().querySelectorAll<HTMLLabelElement>('.defaults-role-grid label')).find(l=>l.textContent?.trim()==='Writer')!.querySelector<HTMLInputElement>('input')!;
  const button=(label:string)=>Array.from(dialog().querySelectorAll<HTMLButtonElement>('.defaults-actions button')).find(b=>b.textContent?.trim()===label)!;
  expect(dialog().open).toBe(true);expect(writer().checked).toBe(true);expect(button('Apply').disabled).toBe(false);
  // While this true modal is open, another selected profile cannot take over
  // its draft even if the admitted component boundary receives an event.
  component.nativeIntent({intent:intent(state,id(7),{kind:'set_role',profileId:'other-profile',profileRevision:8,role:'reviewer',enabled:true}),activation:click()},f.owner.epoch());await settle();
  expect(dialog().textContent).toContain('Experiment profile');expect(dialog().textContent).not.toContain('Other profile');expect(writer().checked).toBe(true);
  expect(f.owner.snapshot()?.profiles?.[0]?.roles).toEqual(['researcher']);expect(f.owner.phase()).toBe('ready');expect(f.sent).toHaveLength(1);
  button('Cancel').click();await settle();expect(root.querySelector('dialog')).toBeNull();expect(f.sent).toHaveLength(1);
  invoke(id(5));await settle();
  // Reverting the requested toggle is a no-op; it must not save.
  writer().click();await settle();expect(writer().checked).toBe(false);expect(button('Apply').disabled).toBe(true);
  writer().click();await settle();expect(button('Apply').disabled).toBe(false);button('Apply').click();await settle();
  expect(root.querySelector('dialog')).toBeNull();expect(f.owner.phase()).toBe('applying');expect(f.sent).toHaveLength(2);
  expect(f.sent.at(-1)).toMatchObject({intent:{viewId:state.viewId,expectedRevision:state.revision,requestId:id(5),
    command:{kind:'apply_profile_defaults',profileId:'saved-profile',profileRevision:3,contextBudget:'4096',roles:{researcher:true,writer:true}}}});
  expect(state.profiles![0]!.roles).toEqual(['researcher']);
  // Only the exact accepted receipt and new authoritative snapshot update.
  f.emit(defaultsResult('applied',id(5)));await settle();
  const actual:SettingsSnapshot={...state,viewId:id(6),revision:2,profiles:[{...state.profiles![0]!,revision:4,roles:['researcher','writer']},otherProfile]};
  f.emit(snapshot(actual));await settle();expect(f.owner.snapshot()).toEqual(actual);expect(f.sent).toHaveLength(2);
  instance.destroy();
 });

});


describe('Add Agent preset discovery handoff',()=>{
 const choices:NonNullable<SettingsSnapshot['addAgentChoices']>=[
  {preset:'codex',status:'found'},{preset:'antigravity',status:'missing'},{preset:'gemini',status:'scanning'},
  {preset:'opencode',status:'unsupported'},{preset:'custom',status:'manual'}
 ];
 const catalog:SettingsSnapshot={...initial,addAgentChoices:choices};
 it('rejects invalid/private claims and gives no authority for unissued presets or generic paths',()=>{
  expect(decodeNativeAgentSettingsOwnerSnapshot(catalog)).toEqual(catalog);
  expect(decodeAgentSettings(catalog,true)).toBeUndefined();
  expect(matchSettingsIntent(catalog,intent(catalog,id(2),{kind:'add_profile_preset',preset:'codex'}),true)).toBeUndefined();
  const invalid=[
   [...choices.slice(0,4),choices[0]],choices.slice(0,4),
   [...choices.slice(0,4),{preset:'custom',status:'found'}],
   [...choices.slice(0,4),{preset:'custom',status:'manual',path:'/private'}],
   [...choices.slice(0,4),{preset:'unknown',status:'manual'}]
  ];
  for(const addAgentChoices of invalid)expect(decodeNativeAgentSettingsOwnerSnapshot({...catalog,addAgentChoices})).toBeUndefined();
  expect(decodeNativeAgentSettingsOwnerSnapshot({...catalog,capabilities:{...catalog.capabilities,addProfile:false}})).toBeUndefined();
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot());unitActualActivation(f.owner);
  expect(f.owner.request(intent(initial,id(2),{kind:'add_profile_preset',preset:'codex'}),click(),f.owner.epoch())).toBe(false);
  f.owner.dispose();
 });
 it('renders actual issued status rows in one modal, Cancel returns without action, and synthetic click cannot launch native form',async()=>{
  supplyDialogPlatform();
  const f=fixture();f.emit(ready());
  await TestBed.configureTestingModule({imports:[NativeSettingsWindow],providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]}).compileComponents();
  const mounted=TestBed.createComponent(NativeSettingsWindow);mounted.detectChanges();f.emit(snapshot(catalog));await mounted.whenStable();
  const node=mounted.nativeElement as HTMLElement;
  const add=node.querySelector<HTMLButtonElement>('.agent-settings-add')!;expect(add).toBeTruthy();add.click();await mounted.whenStable();
  const dialog=node.querySelector<HTMLDialogElement>('lit-add-agent-modal dialog')!;expect(dialog.open).toBe(true);
  expect([...dialog.querySelectorAll('.add-agent-choice')].map(n=>[n.querySelector('span')?.textContent,n.querySelector('small')?.textContent])).toEqual([
   ['Codex','Detected locally'],['Google Antigravity','Not detected'],['Gemini CLI','Detecting…'],['OpenCode','Unsupported'],['Custom program','Browse or enter path']
  ]);
  expect(f.sent).toHaveLength(1);
  dialog.querySelector<HTMLButtonElement>('.add-agent-choice')!.click();expect(f.sent).toHaveLength(1);
  [...dialog.querySelectorAll<HTMLButtonElement>('button')].find(b=>b.textContent?.trim()==='Cancel')!.click();await mounted.whenStable();
  expect(node.querySelector('lit-add-agent-modal')).toBeNull();expect(f.sent).toHaveLength(1);
  mounted.destroy();
 });
 it('exact actual activation passes only the selected closed preset once; not save or install',()=>{
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot(catalog));unitActualActivation(f.owner);
  const epoch=f.owner.epoch();
  const requested=intent(catalog,id(2),{kind:'add_profile_preset',preset:'gemini'});
  expect(f.owner.request({...requested,command:{...requested.command,path:'/private'}} as unknown as SettingsIntent,click(),epoch)).toBe(false);
  expect(f.owner.request({...requested,expectedRevision:8},click(),epoch)).toBe(false);
  expect(f.owner.request(requested,click(),epoch)).toBe(true);
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:requested});
  expect(f.owner.phase()).toBe('handoff');expect(f.owner.snapshot()).toBeNull();
  expect(f.owner.request(requested,click(),epoch)).toBe(false);
  f.owner.dispose();
 });
});

describe('Actual native MCP manager entry',()=>{
 it('only the dedicated native MCP manager affordance may open the existing reviewed form; no optimistic save',async()=>{
  const state:SettingsSnapshot={...initial,nativeMcpManager:true};const action=intent(state,id(20),{kind:'open_mcp_manager'});
  expect(decodeAgentSettings(state,true)).toBeUndefined();expect(decodeNativeAgentSettingsOwnerSnapshot(state)).toEqual(state);
  expect(decodeNativeAgentSettingsReadOnlySnapshot({...state,capabilities:{editRoles:false,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:false,editProfile:false,deleteProfile:false}})).toBeUndefined();
  expect(decodeNativeAgentSettingsOwnerSnapshot({...state,nativeMcpManager:false})).toBeUndefined();
  expect(matchSettingsIntent(state,action,true)).toBeUndefined();expect(matchSettingsIntent(initial,action,true,true)).toBeUndefined();expect(matchSettingsIntent(state,action,true,true)).toEqual(action.command);
  for(const field of ['endpoint','presetId','approved','profileId'])expect(matchSettingsIntent(state,{...action,command:{...action.command,[field]:'private'}},true,true)).toBeUndefined();
  const f=fixture();f.emit(ready());TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});const instance=TestBed.createComponent(NativeSettingsWindow);await instance.whenStable();f.emit(snapshot(state));await instance.whenStable();const root=instance.nativeElement as HTMLElement;
  [...root.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')].find(b=>b.textContent?.trim()==='MCP')!.click();await instance.whenStable();
  const manage=[...root.querySelectorAll<HTMLButtonElement>('.agent-settings-actions button')].find(b=>b.textContent?.trim()==='Manage connections')!;expect(manage).toBeDefined();expect(root.querySelectorAll('.agent-resource-row')).toHaveLength(2);manage.click();await instance.whenStable();expect(f.sent).toHaveLength(1);
  const epoch=f.owner.epoch();expect(f.owner.request(action,click(),epoch)).toBe(false);unitActualActivation(f.owner);expect(f.owner.request(action,click(),epoch)).toBe(true);expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:action});expect(f.owner.phase()).toBe('handoff');expect(f.owner.snapshot()).toBeNull();expect(f.owner.request(action,click(),epoch)).toBe(false);
  const fresh:SettingsSnapshot={...state,viewId:id(21),revision:2};f.emit(snapshot(fresh));expect(f.owner.snapshot()).toBeNull();f.emit(ended(state.viewId,id(20)));f.emit(snapshot(fresh));expect(f.owner.snapshot()?.mcpPresets).toEqual(initial.mcpPresets);expect(f.sent).toHaveLength(2);
  instance.destroy();
 });
});

describe('Dedicated native packaged Global builtin preference Apply',()=>{
 const resource:NonNullable<SettingsSnapshot['resources']>[number]={id:'builtin.skills.author-skill',revision:1,name:'Author skill',level:'global',module:'skills',selected:true,effective:true,editable:false};
 const state:SettingsSnapshot={...initial,nativeGlobalBuiltin:true,resources:[resource]};
 const local=(requestId:string)=>intent(state,requestId,{kind:'review_global_builtin',resourceId:resource.id,resourceRevision:resource.revision,enabled:false});
 const apply=(requestId:string):NativeGlobalBuiltinIntent=>({version:1,type:'agent.settings.review',viewId:state.viewId,expectedRevision:state.revision,requestId,
  command:{kind:'apply_global_builtin',resourceId:resource.id,resourceRevision:resource.revision,enabled:false}});
 const actualResult=(requestId:string,outcome:'applied'|'rejected'|'uncertain')=>({version:1,type:'agent.settings.owner.global-builtin-result',binding,viewId:state.viewId,requestId,outcome});
 it('strict native-only read and final command, no generic resource/foreign scope or fake profile receipt',()=>{
  expect(decodeAgentSettings(state,true)).toBeUndefined();expect(decodeNativeAgentSettingsOwnerSnapshot(state)).toEqual(state);
  expect(decodeNativeAgentSettingsReadOnlySnapshot({...state,capabilities:{editProfile:false,editRoles:false,deleteProfile:false,addProfile:false,editResource:false,editWorkspacePolicy:false,reviewPending:false}})).toBeUndefined();
  for(const bad of [{...resource,level:'task'},{...resource,id:'workspace.skills.author-skill'},{...resource,id:'builtin.workflows.author-skill'},{...resource,revision:2},{...resource,editable:true},{...resource,applied:true},{...resource,effective:false}]){
   expect(decodeNativeAgentSettingsOwnerSnapshot({...state,resources:[bad]})).toBeUndefined();
  }
  expect(matchSettingsIntent(state,local(id(30)),true)).toBeUndefined();
  expect(matchSettingsIntent(state,local(id(30)),true,true)).toEqual(local(id(30)).command);
  expect(matchSettingsIntent(state,apply(id(30)),true,true)).toBeUndefined();
  expect(matchNativeGlobalBuiltin(state,apply(id(30)))).toEqual(apply(id(30)).command);
  for(const extra of [{level:'global'},{digest:'private'},{approved:true},{resourceRevision:2},{resourceId:'builtin.skills.unknown'},{enabled:true}]){
   expect(matchNativeGlobalBuiltin(state,{...apply(id(30)),command:{...apply(id(30)).command,...extra}})).toBeUndefined();
  }
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot(state));unitActualActivation(f.owner);
  const epoch=f.owner.epoch();expect(f.owner.request(local(id(30)),click(),epoch)).toBe(false);
  expect(f.owner.request(apply(id(30)),click(),epoch)).toBe(true);
  expect(f.owner.phase()).toBe('applying');expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:apply(id(30))});
  f.emit(defaultsResult('applied',id(30)));f.emit(ended(state.viewId,id(30)));
  f.emit(actualResult(id(31),'applied'));f.emit({...actualResult(id(30),'applied'),profileRevision:4});
  expect(f.owner.phase()).toBe('applying');expect(f.owner.result()).toBeNull();
  f.emit(actualResult(id(30),'uncertain'));expect(f.owner.result()).toBe('uncertain');expect(f.owner.phase()).toBe('refreshing');
  f.emit(actualResult(id(30),'applied'));expect(f.owner.result()).toBe('uncertain');
  const fresh:SettingsSnapshot={...state,viewId:id(31),revision:2,resources:[{...resource,revision:2,selected:false,effective:false}]};
  f.emit(snapshot(fresh));expect(f.owner.snapshot()).toEqual(fresh);expect(f.sent).toHaveLength(2);
  expect(f.owner.request(apply(id(30)),click(),epoch)).toBe(false);f.owner.dispose();
 });
 it('one real compact Angular Global draft with Cancel/no-op, exact Apply, and fresh authoritative readback',async()=>{
  supplyDialogPlatform();const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};await settle();f.emit(snapshot(state));await settle();
  const root=instance.nativeElement as HTMLElement;
  [...root.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')].find(b=>b.textContent?.trim()==='Skills')!.click();await settle();
  const checkbox=()=>root.querySelector<HTMLInputElement>('.agent-resource-row input')!;
  expect(checkbox().checked).toBe(true);expect(checkbox().disabled).toBe(false);
  checkbox().click();await settle();expect(f.sent).toHaveLength(1);expect(root.querySelector('lit-native-global-builtin-modal dialog')).toBeNull();
  // TestBed cannot originate a trusted OS click; inject the already
  // admitted panel event at the same component boundary, then operate
  // the actual Angular modal controls and independently fenced owner.
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  const open=(requestId:string)=>component.nativeIntent({intent:local(requestId),activation:click()},f.owner.epoch());
  const dialog=()=>root.querySelector<HTMLDialogElement>('lit-native-global-builtin-modal dialog')!;
  const draft=()=>dialog().querySelector<HTMLInputElement>('input')!;
  const button=(name:string)=>Array.from(dialog().querySelectorAll<HTMLButtonElement>('.builtin-actions button')).find(b=>b.textContent?.trim()===name)!;
  open(id(40));await settle();expect(dialog().open).toBe(true);expect(draft().checked).toBe(false);expect(checkbox().checked).toBe(true);
  expect(dialog().textContent).toContain('Author skill');expect(button('Apply').disabled).toBe(false);
  button('Cancel').click();await settle();expect(dialog()).toBeNull();expect(f.sent).toHaveLength(1);expect(checkbox().checked).toBe(true);
  open(id(41));await settle();draft().click();await settle();expect(button('Apply').disabled).toBe(true);expect(f.sent).toHaveLength(1);
  draft().click();await settle();expect(button('Apply').disabled).toBe(false);button('Apply').click();await settle();
  expect(f.owner.phase()).toBe('applying');expect(dialog()).toBeNull();expect(f.sent).toHaveLength(2);
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:apply(id(41))});expect(resource.selected).toBe(true);
  f.emit(actualResult(id(41),'applied'));await settle();expect(f.owner.phase()).toBe('refreshing');expect(f.owner.snapshot()).toBeNull();
  const actual:SettingsSnapshot={...state,viewId:id(42),revision:2,resources:[{...resource,revision:2,selected:false,effective:false}]};
  f.emit(snapshot(actual));await settle();expect(f.owner.snapshot()).toEqual(actual);expect(f.sent).toHaveLength(2);
  instance.destroy();
 });
});

describe('Dedicated native global Rules Apply',()=>{
 const state:SettingsSnapshot={...initial,nativeGlobalRules:true,ownerRules:[{level:'global',savedRevision:'7',rules:['Original']}]};
 const local=(requestId:string)=>intent(state,requestId,{kind:'review_global_rules',savedRevision:'7'});
 const apply=(requestId:string,rules=['Exact new rule']):NativeGlobalRulesIntent=>({version:1,type:'agent.settings.review',viewId:state.viewId,expectedRevision:state.revision,requestId,
  command:{kind:'apply_global_rules',savedRevision:'7',rules}});
 const result=(requestId:string,outcome:'applied'|'rejected'|'uncertain')=>({version:1,type:'agent.settings.owner.global-rules-result',binding,viewId:state.viewId,requestId,outcome});
 it('isolates native rule review, rejects stale/foreign/invalid rows, and settles only the matching actual result',()=>{
  expect(decodeAgentSettings(state,true)).toBeUndefined();expect(decodeNativeAgentSettingsOwnerSnapshot(state)).toEqual(state);
  expect(decodeNativeAgentSettingsOwnerSnapshot({...state,ownerRules:[]})).toBeUndefined();
  expect(decodeNativeAgentSettingsReadOnlySnapshot({...state,capabilities:{editProfile:false,editRoles:false,deleteProfile:false,addProfile:false,editResource:false,editWorkspacePolicy:false,reviewPending:false}})).toBeUndefined();
  expect(matchSettingsIntent(state,local(id(70)),true)).toBeUndefined();
  expect(matchSettingsIntent(state,apply(id(70)),true,true)).toBeUndefined();
  expect(matchNativeGlobalRules(state,apply(id(70)))).toEqual(apply(id(70)).command);
  for(const rules of [['Original'],[' '],['中'.repeat(342)],Array(9).fill('row'),['\u0000']])expect(matchNativeGlobalRules(state,apply(id(70),rules))).toBeUndefined();
  for(const extra of [{scope:'global'},{savedRevision:'6'},{approved:true},{path:'private'}])
   expect(matchNativeGlobalRules(state,{...apply(id(70)),command:{...apply(id(70)).command,...extra}})).toBeUndefined();
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot(state));unitActualActivation(f.owner);const epoch=f.owner.epoch();
  expect(f.owner.request(local(id(70)),click(),epoch)).toBe(false);
  expect(f.owner.request(apply(id(70)),click(),epoch)).toBe(true);expect(f.owner.phase()).toBe('applying');
  expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:apply(id(70))});
  f.emit(defaultsResult('applied',id(70)));f.emit(ended(state.viewId,id(70)));f.emit({...result(id(70),'applied'),type:'agent.settings.owner.global-builtin-result'});f.emit(result(id(71),'applied'));
  expect(f.owner.result()).toBeNull();expect(f.owner.phase()).toBe('applying');
  f.emit(result(id(70),'uncertain'));expect(f.owner.result()).toBe('uncertain');expect(f.owner.phase()).toBe('refreshing');
  f.emit(result(id(70),'applied'));expect(f.owner.result()).toBe('uncertain');
  const fresh:SettingsSnapshot={...state,viewId:id(72),revision:2,ownerRules:[{level:'global',savedRevision:'8',rules:['Exact new rule']}]};
  f.emit(snapshot(fresh));expect(f.owner.snapshot()).toEqual(fresh);expect(f.sent).toHaveLength(2);
  expect(f.owner.request(apply(id(70)),click(),epoch)).toBe(false);f.owner.dispose();
 });
 it('actual Angular Rules modal retains old saved text until Apply/readback, and Cancel does not write',async()=>{
  supplyDialogPlatform();const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const instance=TestBed.createComponent(NativeSettingsWindow);const settle=async()=>{instance.detectChanges();await instance.whenStable();instance.detectChanges()};await settle();f.emit(snapshot(state));await settle();
  const root=instance.nativeElement as HTMLElement;
  [...root.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')].find(b=>b.textContent?.trim()==='Rules')!.click();await settle();
  expect(root.querySelector('.agent-rule-text')?.textContent).toContain('Original');
  expect([...root.querySelectorAll<HTMLButtonElement>('.agent-settings-actions button')].some(b=>b.textContent?.trim()==='Edit')).toBe(true);
  const component=instance.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  const open=(requestId:string)=>component.nativeIntent({intent:local(requestId),activation:click()},f.owner.epoch());
  const dialog=()=>root.querySelector<HTMLDialogElement>('lit-native-global-rules-modal dialog')!;
  const button=(name:string)=>Array.from(dialog().querySelectorAll<HTMLButtonElement>('.rules-actions button')).find(b=>b.textContent?.trim()===name)!;
  const text=(value:string)=>{const input=dialog().querySelector<HTMLTextAreaElement>('textarea')!;input.value=value;input.dispatchEvent(new Event('input',{bubbles:true}));};
  open(id(73));await settle();expect(dialog().open).toBe(true);expect(button('Apply').disabled).toBe(true);
  text('Cancelled');await settle();expect(button('Apply').disabled).toBe(false);button('Cancel').click();await settle();
  expect(dialog()).toBeNull();expect(f.sent).toHaveLength(1);expect(root.querySelector('.agent-rule-text')?.textContent).toContain('Original');
  open(id(74));await settle();text('中'.repeat(342));await settle();expect(button('Apply').disabled).toBe(true);
  text('Exact new rule');await settle();expect(button('Apply').disabled).toBe(false);button('Apply').click();await settle();
  expect(dialog()).toBeNull();expect(f.owner.phase()).toBe('applying');expect(f.sent.at(-1)).toEqual({version:1,type:'agent.settings.owner.request',binding,intent:apply(id(74))});
  f.emit(result(id(74),'applied'));await settle();expect(f.owner.snapshot()).toBeNull();
  const fresh:SettingsSnapshot={...state,viewId:id(75),revision:2,ownerRules:[{level:'global',savedRevision:'8',rules:['Exact new rule']}]};
  f.emit(snapshot(fresh));await settle();expect(f.owner.snapshot()).toEqual(fresh);expect(f.sent).toHaveLength(2);
  instance.destroy();
 });
});

describe('Actual native MCP presentation and guarded form handoff',()=>{
 const state:SettingsSnapshot={...initial,nativeMcpManager:true,nativeMcpPanel:{presets:'available',rows:[
  {alias:id(80),name:'Index',kind:'preset',status:'saved'},{alias:id(81),name:'Index',kind:'preset',status:'saved'},
  {alias:id(82),name:'Index',kind:'connection',status:'ready'},{alias:id(83),name:'Connection 2',kind:'connection',status:'busy'}]}};
 const target=()=>intent(state,id(85),{kind:'open_mcp_row',row:id(81),action:'delete'});
 it('admits only actual native row alias and operation; does not expose endpoint or claim success',()=>{
  expect(decodeAgentSettings(state,true)).toBeUndefined();expect(decodeNativeAgentSettingsOwnerSnapshot(state)).toEqual(state);
  expect(decodeNativeAgentSettingsReadOnlySnapshot(state)).toBeUndefined();
  expect(decodeNativeAgentSettingsOwnerSnapshot({...state,nativeMcpManager:undefined})).toBeUndefined();
  const rows=state.nativeMcpPanel!.rows;
  for(const extra of [{endpoint:'http://127.0.0.1/private'},{serverId:'internal'},{token:'secret'},{alias:rows[1]!.alias},{name:'sk-private'}]){
   expect(decodeNativeAgentSettingsOwnerSnapshot({...state,nativeMcpPanel:{presets:'available',rows:[{...rows[0],...extra},...rows.slice(1)]}})).toBeUndefined();
  }
  expect(matchSettingsIntent(state,target(),true)).toBeUndefined();
  expect(matchSettingsIntent(state,{...target(),command:{kind:'open_mcp_row',row:id(83),action:'disconnect'}},true,true)).toBeUndefined();
  expect(matchSettingsIntent(state,{...target(),command:{...target().command,approved:true}},true,true)).toBeUndefined();
  const f=fixture();f.emit(ready());f.owner.start();f.emit(snapshot(state));unitActualActivation(f.owner);const epoch=f.owner.epoch();
  expect(f.owner.request(target(),click(),epoch)).toBe(true);expect(f.owner.phase()).toBe('handoff');expect(f.owner.snapshot()).toBeNull();expect(f.owner.result()).toBeNull();
  expect(f.owner.request(target(),click(),epoch)).toBe(false);
  f.emit(ended(state.viewId,id(85)));expect(f.owner.phase()).toBe('retired');
  const next:SettingsSnapshot={...state,viewId:id(86),revision:2,nativeMcpPanel:{presets:'available',rows:[{alias:id(87),name:'Index',kind:'preset',status:'saved'}]}};
  f.emit(snapshot(next));expect(f.owner.snapshot()).toEqual(next);expect(f.owner.result()).toBeNull();expect(f.owner.request(target(),click(),epoch)).toBe(false);
  f.owner.dispose();
 });
 it('actual Angular MCP list opens locally; cancel is inert, duplicate labels retain distinct exact action rows',async()=>{
  supplyDialogPlatform();const f=fixture();f.emit(ready());unitActualActivation(f.owner);
  TestBed.configureTestingModule({providers:[{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:f.owner}]});
  const component=TestBed.createComponent(NativeSettingsWindow);const draw=async()=>{component.detectChanges();await component.whenStable();component.detectChanges()};await draw();f.emit(snapshot(state));await draw();
  const root:HTMLElement=component.nativeElement;
  Array.from(root.querySelectorAll<HTMLButtonElement>('.agent-settings-nav button')).find(b=>b.textContent?.trim()==='MCP')!.click();await draw();
  const control=component.componentInstance as unknown as {nativeIntent(e:{intent:SettingsIntent;activation:Event},epoch:number):void};
  const open=()=>control.nativeIntent({intent:intent(state,id(84),{kind:'open_mcp_manager'}),activation:click()},f.owner.epoch());
  const dialog=()=>root.querySelector<HTMLDialogElement>('lit-native-mcp-manager-modal dialog');
  open();await draw();expect(dialog()?.open).toBe(true);expect(f.sent).toHaveLength(1);
  expect(dialog()?.querySelectorAll('.mcp-manager-row')).toHaveLength(4);
  expect(dialog()?.textContent).toContain('Ready (local)');expect(dialog()?.textContent).not.toContain(id(80));
  const cancel=new Event('cancel',{cancelable:true});dialog()!.dispatchEvent(cancel);await draw();expect(dialog()).toBeNull();expect(f.sent).toHaveLength(1);
  open();await draw();const deletes=Array.from(dialog()!.querySelectorAll<HTMLButtonElement>('button')).filter(b=>b.textContent?.trim()==='Delete');expect(deletes).toHaveLength(2);
  deletes[1]!.click();await draw();expect(dialog()).toBeNull();expect(f.owner.phase()).toBe('handoff');expect(f.sent).toHaveLength(2);
  expect(f.sent.at(-1)).toMatchObject({version:1,type:'agent.settings.owner.request',binding,intent:{viewId:state.viewId,expectedRevision:1,command:{kind:'open_mcp_row',row:id(81),action:'delete'}}});
  expect(f.owner.result()).toBeNull();component.destroy();
 });
});
