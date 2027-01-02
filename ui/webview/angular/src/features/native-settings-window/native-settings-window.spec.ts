import {TestBed} from '@angular/core/testing';
import {describe,it,expect,vi} from 'vitest';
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
});
