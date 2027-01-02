import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {NativeAddAgentForm,NATIVE_ADD_AGENT_PORT} from './native-add-agent-form';
import {NativeAddAgentStore} from './native-add-agent-store';
import {decodeNativeAddAgentSnapshot,matchNativeAddAgentIntent,type NativeAddAgentPort,type NativeAddAgentSnapshot} from './native-add-agent-contract';
const scope='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',requestId='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const trusted={isTrusted:true} as Event;
const snap=(patch:Partial<NativeAddAgentSnapshot>={}):NativeAddAgentSnapshot=>({
 version:1,scope,revision:1,preset:'custom',status:'manual',pathState:'file',name:'Research Agent',argumentCount:2,recognized:[],
 commands:{browseFile:true,browseFolder:true,nativeDetails:true,apply:true,cancel:true},...patch
});
function fixture(start:NativeAddAgentSnapshot=snap()){
 let next:unknown=start;
 const port:NativeAddAgentPort={scope,read:vi.fn(async()=>next),command:vi.fn(async()=>{})};
 return {port,next:(raw:unknown)=>{next=raw;}};
}
afterEach(()=>TestBed.resetTestingModule());
describe('Native Add Agent actual draft owner contract',()=>{
 it('refuses private paths, arguments, foreign scope, unissued recognized types and installation/approval commands',()=>{
  expect(decodeNativeAddAgentSnapshot(snap(),scope)).toEqual(snap());
  for(const raw of [{...snap(),program:'/private'},{...snap(),arguments:['private']},snap({name:'sk-secret'}),
   snap({recognized:['gemini']}),snap({argumentCount:129}),snap({status:'found'}),snap({pathState:'none'}),snap({scope:requestId})])
    expect(decodeNativeAddAgentSnapshot(raw,scope)).toBeUndefined();
  const intent={version:1,scope,expectedRevision:1,requestId,command:{kind:'apply',name:'User title'}};
  expect(matchNativeAddAgentIntent(snap(),intent)).toEqual(intent);
  for(const command of [{kind:'apply',name:'/private'},{kind:'apply',name:'sk-secret'},{kind:'apply',name:'Good',path:'/private'},
   {kind:'browse_file',path:'/private'},{kind:'apply_detected',preset:'gemini'},{kind:'install'},{kind:'probe'},{kind:'authenticate'},{kind:'approve'}])
    expect(matchNativeAddAgentIntent(snap(),{...intent,command})).toBeUndefined();
 });
 it('mounts real Angular form with compact actual fields and no raw paths; two-way title and native file intent',async()=>{
  const f=fixture();await TestBed.configureTestingModule({imports:[NativeAddAgentForm],providers:[{provide:NATIVE_ADD_AGENT_PORT,useValue:f.port}]}).compileComponents();
  const a=TestBed.createComponent(NativeAddAgentForm);a.detectChanges();await a.whenStable();a.detectChanges();
  const root=a.nativeElement as HTMLElement,store=a.debugElement.injector.get(NativeAddAgentStore);
  const name=root.querySelector<HTMLInputElement>('input[aria-label="名称"]')!;expect(name.value).toBe('Research Agent');
  expect(root.textContent).toContain('已选择文件');expect(root.textContent).toContain('参数 2');
  expect(root.querySelector('input[type=file]')).toBeNull();expect(root.querySelector('input[type=password]')).toBeNull();
  expect([...root.querySelectorAll('footer button')].map(x=>x.textContent?.trim())).toEqual(['取消','应用']);
  name.value='Revised title';name.dispatchEvent(new Event('input',{bubbles:true}));await a.whenStable();expect(store.name()).toBe('Revised title');
  root.querySelector<HTMLButtonElement>('button[aria-label="浏览文件"]')!.click();expect(f.port.command).not.toHaveBeenCalled();
  expect(await store.submit('browse_file',store.view()!.source,trusted)).toBe(true);
  expect(f.port.command).toHaveBeenCalledWith({version:1,scope,expectedRevision:1,requestId:expect.any(String),command:{kind:'browse_file',name:'Revised title'}},expect.any(AbortSignal));
  expect(store.phase()).toBe('handoff');expect(await store.refresh()).toBe(false);
  a.destroy();
 });
 it('preserves a changed edit across metadata read, rejects old authority and blocked apply, requires exact fresh owner return',async()=>{
  TestBed.configureTestingModule({providers:[NativeAddAgentStore]});const store=TestBed.inject(NativeAddAgentStore),f=fixture();
  expect(store.attach(f.port)).toBe(true);await store.refresh();const old=store.view()!.source;
  store.name.set('我的配置');f.next(snap({revision:2,pathState:'scanning',name:'Default',commands:{...snap().commands,apply:false}}));await store.refresh();
  expect(store.name()).toBe('我的配置');expect(store.view()?.apply).toBe(false);
  expect(await store.submit('apply',old,trusted)).toBe(false);
  expect(await store.submit('apply',store.view()!.source,trusted)).toBe(false);expect(f.port.command).not.toHaveBeenCalled();
  f.next(snap({revision:3}));await store.refresh();const current=store.view()!.source;
  expect(await store.submit('apply',current,trusted)).toBe(true);
  expect(f.port.command).toHaveBeenCalledWith({version:1,scope,expectedRevision:3,requestId:expect.any(String),command:{kind:'apply',name:'我的配置'}},expect.any(AbortSignal));
  expect(await store.submit('apply',current,trusted)).toBe(false);
  expect(store.view()).toBeNull();expect(store.resume()).toBe(true);
  expect(await store.refresh()).toBe(false);expect(store.phase()).toBe('unavailable'); // spent revision cannot resurrect
 });
 it('missing program Apply only requests a native review; recognized path uses only exact shown provider',async()=>{
  TestBed.configureTestingModule({providers:[NativeAddAgentStore]});const store=TestBed.inject(NativeAddAgentStore),f=fixture(snap({preset:'gemini',status:'missing',name:null,pathState:'none',argumentCount:0}));
  store.attach(f.port);await store.refresh();expect(await store.submit('apply',store.view()!.source,trusted)).toBe(true);
  expect(f.port.command).toHaveBeenCalledWith({version:1,scope,expectedRevision:1,requestId:expect.any(String),command:{kind:'apply'}},expect.any(AbortSignal));
  f.next(snap({revision:2,pathState:'recognized',recognized:['codex'],commands:{...snap().commands,apply:false}}));
  expect(store.resume()).toBe(true);await store.refresh();store.recognition.set('gemini');
  expect(await store.submit('apply',store.view()!.source,trusted)).toBe(false);
  store.recognition.set('codex');expect(await store.submit('apply',store.view()!.source,trusted)).toBe(true);
  expect(f.port.command).toHaveBeenLastCalledWith({version:1,scope,expectedRevision:2,requestId:expect.any(String),command:{kind:'apply_detected',preset:'codex'}},expect.any(AbortSignal));
 });
});
