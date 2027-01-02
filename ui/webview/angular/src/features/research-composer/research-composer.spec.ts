import { TestBed } from '@angular/core/testing';
import { describe, expect, it, afterEach } from 'vitest';
import type { CommandEnvelope, ResearchSnapshot } from '../../../../src/contracts.js';
import { ResearchComposer } from './research-composer';
import { RESEARCH_COMPOSER_HOST, ResearchComposerStore } from './composer-store';

function snapshot(revision=1,overrides:Partial<ResearchSnapshot>={}):ResearchSnapshot {
  return {projectId:'project',taskId:'task',revision,taskTitle:'Research task',status:'running',locale:'zh-CN',
    todos:[],messages:[],canSend:true,canStop:false,canAttach:true,canVoice:false,attachments:[],queueModes:[],queue:[],
    models:{choices:[{id:'mock',label:'Configured model'}],currentId:'mock',selectable:true},
    ...overrides};
}
afterEach(()=>TestBed.resetTestingModule());
describe('ResearchComposer owner-bound state',()=>{
  function setup(){const sent:CommandEnvelope[]=[];TestBed.configureTestingModule({providers:[ResearchComposerStore,{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(e:CommandEnvelope)=>sent.push(e)}}]});return {sent,store:TestBed.inject(ResearchComposerStore)};}
  it('sends exact owner scope once; receipts preserve newer edits and old views cannot dispatch',()=>{
    const {sent,store}=setup();
    expect(store.setSnapshot(snapshot())).toBe(true);
    const a=store.view()!.scope;store.edit(a,'first message');
    expect(store.submit(a)).toBe(true);expect(store.submit(a)).toBe(false);
    expect(sent[0]).toMatchObject({projectId:'project',taskId:'task',expectedRevision:1,command:{kind:'submit',text:'first message'}});
    store.edit(a,'draft added while waiting');
    expect(store.setSnapshot(snapshot(2,{submissionResult:{requestId:sent[0]!.requestId,accepted:true}}))).toBe(true);
    expect(store.view()!.draft).toBe('draft added while waiting');
    expect(store.submit(a)).toBe(false);
    expect(store.dispatch(store.view()!.scope,{kind:'choose',field:'model',id:'not reported'})).toBe(false);
    expect(store.setSnapshot(snapshot(1))).toBe(false);
    expect(store.submit(store.view()!.scope)).toBe(true);
    store.setSnapshot(snapshot(3,{submissionResult:{requestId:sent[1]!.requestId,accepted:true}}));
    expect(store.view()!.draft).toBe('');
  });
  it('queue and single stop action use only actual host flags; scope changes invalidate the prior rendered control',()=>{
    const {sent,store}=setup();store.setSnapshot(snapshot(1,{canSend:false,canStop:true,queueModes:['after_completion']}));
    const old=store.view()!.scope;store.edit(old,'queued');
    expect(store.submit(old,'next_turn')).toBe(false);
    expect(store.sendOrStop(old)).toBe(true);expect(sent[0]!.command).toEqual({kind:'stop'});
    expect(store.submit(old,'after_completion')).toBe(true);
    expect(sent[1]!.command).toEqual({kind:'submit',text:'queued',when:'after_completion'});
    store.setSnapshot(snapshot(1,{taskId:'another'}));expect(store.view()!.draft).toBe('');
    expect(store.dispatch(old,{kind:'pick_attachment'})).toBe(false);
    store.clear();store.setSnapshot(snapshot(1));expect(store.view()!.draft).toBe('');
    expect(store.sendOrStop(old)).toBe(false);
  });
  it('generation rollback and a stale rendered control cannot edit an updated project',()=>{
    const {store,sent}=setup();
    const progress=(generation:string)=>({selection:'task' as const,projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:true,projectGeneration:generation});
    expect(store.setSnapshot(snapshot(4,{progress:progress('1')}))).toBe(true);
    const old=store.view()!.scope;expect(old.generation).toBe('1');
    expect(store.setSnapshot(snapshot(1,{progress:progress('2')}))).toBe(true);
    expect(store.setSnapshot(snapshot(5,{progress:progress('1')}))).toBe(false);
    expect(store.dispatch(old,{kind:'pick_attachment'})).toBe(false);expect(sent).toHaveLength(0);
    expect(store.view()!.scope.generation).toBe('2');
  });
  it('retains IME draft and does not send on composition Enter; no unreported authority',()=>{
    const {sent,store}=setup();store.setSnapshot(snapshot());
    const a=store.view()!.scope;store.composition(a,true);store.edit(a,'中文');
    store.shortcut(a,new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true}));expect(sent).toHaveLength(0);
    store.composition(a,false);store.shortcut(a,new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true}));expect(sent).toHaveLength(1);
    expect(store.dispatch(a,{kind:'set_policy',operation:'delete',scope:'outside',enabled:true})).toBe(false);
    expect(store.dispatch(a,{kind:'voice_input'})).toBe(false);
  });
  it('optional owner has no fallback or invented statistics',()=>{
    TestBed.configureTestingModule({providers:[ResearchComposerStore]});const store=TestBed.inject(ResearchComposerStore);
    store.setSnapshot(snapshot());const v=store.view()!;
    expect(v.enabled).toBe(false);expect(v.sendEnabled).toBe(false);expect(v.usage.ratio).toBe(null);expect(v.usage.summary).toContain('—');expect(v.policy).toBeUndefined();
  });
});
describe('ResearchComposer actual Angular controls',()=>{
  it('preserves native textarea and caret on polling; sends its value through the real button',async()=>{
    const sent:CommandEnvelope[]=[];
    TestBed.configureTestingModule({imports:[ResearchComposer],providers:[{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(e:CommandEnvelope)=>sent.push(e)}}]});
    const fixture=TestBed.createComponent(ResearchComposer);
    fixture.componentRef.setInput('snapshot',snapshot());fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    const root:HTMLElement=fixture.nativeElement,area=root.querySelector('textarea')!;
    area.value='actual typed draft';area.dispatchEvent(new Event('input',{bubbles:true}));
    fixture.detectChanges();await fixture.whenStable();area.setSelectionRange(7,7);
    fixture.componentRef.setInput('snapshot',snapshot(2,{stats:{rounds:3,currentTps:9.12}}));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    expect(root.querySelector('textarea')).toBe(area);expect(area.value).toBe('actual typed draft');expect(area.selectionStart).toBe(7);
    root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.click();fixture.detectChanges();
    expect(sent[0]).toMatchObject({projectId:'project',taskId:'task',expectedRevision:2,command:{kind:'submit',text:'actual typed draft'}});
    root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.click();expect(sent).toHaveLength(1);
  });
});
