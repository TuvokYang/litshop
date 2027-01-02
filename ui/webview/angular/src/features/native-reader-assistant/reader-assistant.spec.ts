import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {ReaderAssistantPanel} from './reader-assistant-panel';
import {ReaderAssistantStore} from './reader-assistant-store';
import {decodeReaderAssistantSnapshot} from './reader-assistant-contract';
import type {NativeReaderAssistantPort,ReaderAssistantSnapshot} from './reader-assistant-contract';

const scope='1a244cd0-c3a8-4a79-a6ca-72d69b9169de';
const snap=(part:Partial<ReaderAssistantSnapshot>={}):ReaderAssistantSnapshot=>({
  version:1,scope,revision:'1',purpose:'conversation',source:{kind:'pdf',page:3},selectedText:'Owner-selected text',
  messages:[],question:null,answer:null,phase:'ready',commands:{send:true,stop:false},context:null,cached:false,saved:false,...part,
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
    const command=owner(store,async()=>snap({purpose:'translation',phase:'completed',commands:{send:false,stop:false},answer:'真实译文',cached:true,saved:true}));
    await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('真实译文');
    expect(fixture.nativeElement.textContent).not.toContain('Owner-selected text');
    expect(fixture.nativeElement.querySelector('textarea')).toBeNull();
    expect(fixture.nativeElement.querySelector('.reader-context')).toBeNull();
    expect(await store.send(trusted())).toBe(false);expect(command).not.toHaveBeenCalled();
  });
  it('keeps committed messages and current answer; sends exact one-use question, context only emitted',async()=>{
    const fixture=TestBed.createComponent(ReaderAssistantPanel),store=fixture.componentInstance.store;
    let value=snap({messages:[{role:'user',text:'Old question'},{role:'assistant',text:'Old reply'}],context:{used:'0',size:'4096'}});
    const command=owner(store,async()=>value);
    await store.refresh();fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('.reader-context')).not.toBeNull();
    store.draft.set('New question');
    expect(await store.send(new Event('click'))).toBe(false);
    value=snap({revision:'3',phase:'running',commands:{send:false,stop:true},messages:value.messages,question:'New question',answer:'partial'});
    const event=trusted();
    expect(await store.send(event)).toBe(true);
    expect(command).toHaveBeenCalledWith({version:1,scope,revision:'1',command:{kind:'send',question:'New question'}},expect.any(AbortSignal));
    expect(await store.send(event)).toBe(false);fixture.detectChanges();
    expect(fixture.nativeElement.textContent).toContain('Old reply');expect(fixture.nativeElement.textContent).toContain('partial');
    value=snap({revision:'4',phase:'stopping',commands:{send:false,stop:false}});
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
});
