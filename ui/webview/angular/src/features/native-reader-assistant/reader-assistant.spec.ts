import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {ReaderAssistantPanel} from './reader-assistant-panel';
import {ReaderAssistantStore} from './reader-assistant-store';
import {decodeReaderAssistantSnapshot} from './reader-assistant-contract';
import type {NativeReaderAssistantPort,ReaderAssistantSnapshot} from './reader-assistant-contract';

const scope='1a244cd0-c3a8-4a79-a6ca-72d69b9169de';
const offers=(part:Partial<ReaderAssistantSnapshot['commands']>={}):ReaderAssistantSnapshot['commands']=>({send:false,stop:false,summarize:false,retrySave:false,settings:false,review:null,...part});
const snap=(part:Partial<ReaderAssistantSnapshot>={}):ReaderAssistantSnapshot=>({
  version:1,scope,revision:'1',purpose:'conversation',source:{kind:'pdf',page:3},selectedText:'Owner-selected text',
  messages:[],question:null,answer:null,phase:'ready',commands:offers({send:true}),review:null,continuationNotice:null,context:null,cached:false,saved:false,...part,
});
const deferred=<T>()=>{let resolve!:(v:T)=>void;const promise=new Promise<T>(r=>resolve=r);return {promise,resolve};};
// Tests exercise the explicit trusted-owner seam; the actual browser sets
// isTrusted. Real native GPUI worker is not simulated by this fixture.
const trusted=()=>({isTrusted:true} as Event);
function owner(store:ReaderAssistantStore,read:NativeReaderAssistantPort['read']){
  const command=vi.fn<NativeReaderAssistantPort['command']>().mockResolvedValue();
  store.attach({scope,read,command});return command;
}
afterEach(()=>TestBed.resetTestingModule());
describe('owned reader assistant projection',()=>{
  it('refuses extra private fields, over-bounds and nonconversation commands',()=>{
    expect(decodeReaderAssistantSnapshot(snap(),scope)).not.toBeNull();
    expect(decodeReaderAssistantSnapshot({...snap(),profile:'secret'},scope)).toBeNull();
    expect(decodeReaderAssistantSnapshot(snap({purpose:'translation'}),scope)).toBeNull();
    expect(decodeReaderAssistantSnapshot(snap({selectedText:'中'.repeat(16384)}),scope)).toBeNull();
    expect(decodeReaderAssistantSnapshot(snap({revision:'18446744073709551616'}),scope)).toBeNull();
    expect(decodeReaderAssistantSnapshot(snap({context:{used:'0',size:'0'}}),scope)).toBeNull();
  });
  it('renders translation result with no question/composer or fake context',async()=>{
    const fixture=TestBed.createComponent(ReaderAssistantPanel),store=fixture.componentInstance.store;
    const command=owner(store,async()=>snap({purpose:'translation',phase:'completed',commands:offers(),answer:'真实译文',cached:true,saved:true}));
    await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('真实译文');
    expect(fixture.nativeElement.textContent).not.toContain('Owner-selected text');
    expect(fixture.nativeElement.querySelector('textarea')).toBeNull();
    expect(fixture.nativeElement.querySelector('.reader-context')).toBeNull();
    expect(await store.send(trusted())).toBe(false);expect(command).not.toHaveBeenCalled();
  });
  it('keeps committed messages and current answer; sends exact one-use question, context only emitted',async()=>{
    const fixture=TestBed.createComponent(ReaderAssistantPanel),store=fixture.componentInstance.store;
    let value=snap({messages:[{role:'user',text:'Old question'},{role:'assistant',text:'**Old reply** <img src="https://foreign.invalid/image.png">'}],context:{used:'0',size:'4096'}});
    const command=owner(store,async()=>value);
    await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('.reader-context')).not.toBeNull();
    store.draft.set('New question');
    expect(await store.send(new Event('click'))).toBe(false);
    value=snap({revision:'3',phase:'running',commands:offers({stop:true}),messages:value.messages,question:'New question',answer:'partial'});
    const event=trusted();
    expect(await store.send(event)).toBe(true);
    expect(command).toHaveBeenCalledWith({version:1,scope,revision:'1',command:{kind:'send',question:'New question'}},expect.any(AbortSignal));
    expect(await store.send(event)).toBe(false);fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('Old reply');expect(fixture.nativeElement.querySelector('lit-message-body strong')?.textContent).toBe('Old reply');
    expect(fixture.nativeElement.querySelector('img[src^="https://foreign.invalid"]')).toBeNull();expect(fixture.nativeElement.textContent).toContain('partial');
    value=snap({revision:'4',phase:'stopping',commands:offers()});
    expect(await store.stop(trusted())).toBe(true);
    expect(command.mock.calls[1]?.[0]).toEqual({version:1,scope,revision:'3',command:{kind:'stop'}});
  });
  it('fences pre-command reads, consumed offers, and stale owner retirement',async()=>{
    TestBed.configureTestingModule({providers:[ReaderAssistantStore]});
    const store=TestBed.inject(ReaderAssistantStore),late=deferred<unknown>();
    const read=vi.fn<NativeReaderAssistantPort['read']>().mockResolvedValueOnce(snap()).mockReturnValueOnce(late.promise).mockResolvedValueOnce(snap());
    const command=owner(store,read);await store.refresh();
    store.draft.set('send');const stale=store.refresh();
    expect(await store.send(trusted())).toBe(true);
    store.draft.set('second');expect(store.canSend()).toBe(false);
    late.resolve(snap({revision:'99'}));expect(await stale).toBe(false);
    expect(store.snapshot()?.revision).toBe('1');expect(command).toHaveBeenCalledTimes(1);
    const next=deferred<unknown>();read.mockReturnValueOnce(next.promise);
    const readOld=store.refresh();store.detach();next.resolve(snap({revision:'100'}));
    expect(await readOld).toBe(false);expect(store.snapshot()).toBeNull();
  });
  it('renders complete actual launch and prompt review, refuses stale/wrong decisions without sending raw review data',async()=>{
    const fixture=TestBed.createComponent(ReaderAssistantPanel),store=fixture.componentInstance.store;
    const launch:ReaderAssistantSnapshot['review']={kind:'launch',notice:'Exact launch review',name:'Reading worker',program:'worker.exe',arguments:'["--test","<x>"]',
      digest:'a'.repeat(64),route:'Direct network',auxiliaries:['helper.exe · '+ 'b'.repeat(64)],model:'configured-model',persistentAuth:true,authNotice:'Use isolated authentication directory'};
    const prompt:ReaderAssistantSnapshot['review']={kind:'prompt',notice:'Exact prompt review',question:'New question',history:'complete retained history <unsafe>',historyNotice:'Complete history disclosure',configuration:'actual reported options',configurationNotice:'Current actual provider configuration'};
    let value=snap({phase:'review-required',commands:offers({review:'launch'}),review:launch});
    const command=owner(store,async()=>value);await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('worker.exe');expect(fixture.nativeElement.textContent).toContain('<x>');
    expect(fixture.nativeElement.textContent).toContain('a'.repeat(64));expect(fixture.nativeElement.querySelector('textarea')).toBeNull();
    expect(fixture.nativeElement.querySelector('x')).toBeNull();
    expect(await store.decideReview(new Event('click'),'1','launch',true)).toBe(false);
    expect(await store.decideReview(trusted(),'1','prompt',true)).toBe(false);
    value=snap({revision:'2',phase:'review-required',commands:offers({review:'prompt'}),review:prompt});
    const event=trusted();expect(await store.decideReview(event,'1','launch',true)).toBe(true);
    expect(command.mock.calls[0]?.[0]).toEqual({version:1,scope,revision:'1',command:{kind:'allow-launch'}});
    fixture.detectChanges();expect(fixture.nativeElement.textContent).toContain('complete retained history <unsafe>');
    expect(fixture.nativeElement.textContent).toContain('actual reported options');
    expect(await store.decideReview(event,'2','prompt',true)).toBe(false);
    expect(await store.decideReview(trusted(),'1','launch',true)).toBe(false);
    value=snap({revision:'3',phase:'ready',commands:offers({send:true})});
    expect(await store.decideReview(trusted(),'2','prompt',false)).toBe(true);
    expect(command.mock.calls[1]?.[0]).toEqual({version:1,scope,revision:'2',command:{kind:'deny-prompt'}});
  });
  it('supports summary, exact save retry, and missing translator settings but no manually approved translation',async()=>{
    const fixture=TestBed.createComponent(ReaderAssistantPanel),store=fixture.componentInstance.store;
    const prompt:ReaderAssistantSnapshot['review']={kind:'prompt',notice:'Exact prompt review',question:'Summarize the selected passage.',history:null,historyNotice:null,configuration:null,configurationNotice:null};
    expect(decodeReaderAssistantSnapshot(snap({purpose:'translation',phase:'review-required',review:prompt,commands:offers({review:'prompt'})}),scope)).toBeNull();
    expect(decodeReaderAssistantSnapshot(snap({phase:'review-required',commands:offers({review:'prompt'}),review:{...prompt,history:null,extra:'untrusted'} as ReaderAssistantSnapshot['review']}),scope)).toBeNull();
    let value=snap({purpose:'summary',commands:offers({summarize:true})});
    const command=owner(store,async()=>value);await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('总结');expect(fixture.nativeElement.querySelector('textarea')).toBeNull();
    value=snap({revision:'2',purpose:'summary',phase:'review-required',review:prompt,commands:offers({review:'prompt'})});
    expect(await store.summarize(trusted(),'1')).toBe(true);
    expect(command.mock.calls[0]?.[0]).toEqual({version:1,scope,revision:'1',command:{kind:'summarize'}});
    value=snap({revision:'3',purpose:'summary',phase:'failed',answer:'Actual summary',commands:offers({retrySave:true})});
    expect(await store.decideReview(trusted(),'2','prompt',true)).toBe(true);fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('Actual summary');
    expect(fixture.nativeElement.textContent).toContain('重试保存');
    value=snap({revision:'4',purpose:'summary',phase:'completed',answer:'Actual summary',saved:true,commands:offers()});
    expect(await store.retrySave(trusted(),'3')).toBe(true);expect(command.mock.calls[2]?.[0]).toEqual({version:1,scope,revision:'3',command:{kind:'retry-save'}});
    value=snap({revision:'5',purpose:'translation',phase:'missing-model',commands:offers({settings:true})});
    await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('打开设置');expect(fixture.nativeElement.querySelector('textarea')).toBeNull();
    expect(fixture.nativeElement.querySelector('select')).toBeNull();
    expect(await store.settings(trusted(),'5')).toBe(true);expect(command.mock.calls[3]?.[0]).toEqual({version:1,scope,revision:'5',command:{kind:'open-settings'}});
  });

});
