import { TestBed } from '@angular/core/testing';
import { COMPOSITION_BUFFER_MODE } from '@angular/forms';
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
  it('accepts buffered Chinese composition from the still-mounted input after a same-scope snapshot, but sends only the current revision',async()=>{
    const sent:CommandEnvelope[]=[];
    TestBed.configureTestingModule({imports:[ResearchComposer],providers:[{provide:COMPOSITION_BUFFER_MODE,useValue:true},{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(e:CommandEnvelope)=>sent.push(e)}}]});
    const fixture=TestBed.createComponent(ResearchComposer),store=fixture.componentInstance.store;
    const progress={selection:'task' as const,projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:true,projectGeneration:'1'};
    fixture.componentRef.setInput('snapshot',snapshot(1,{progress}));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    const root:HTMLElement=fixture.nativeElement,area=root.querySelector('textarea')!;
    area.focus();area.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
    area.value='zhong';area.dispatchEvent(new Event('input',{bubbles:true}));
    expect(store.view()!.draft).toBe(''); // actual Angular IME buffering
    expect(store.setSnapshot(snapshot(2,{progress,stats:{rounds:2}}))).toBe(true);
    // No detectChanges: the active DOM is still bound to revision 1.
    area.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true,bubbles:true,cancelable:true}));
    expect(sent).toHaveLength(0);
    area.value='中文输入';area.dispatchEvent(new CompositionEvent('compositionend',{data:'中文输入',bubbles:true}));
    expect(store.view()!.draft).toBe('中文输入');expect(sent).toHaveLength(0);
    fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    expect(root.querySelector('textarea')).toBe(area);expect(area.value).toBe('中文输入');
    root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.click();
    expect(sent).toHaveLength(1);expect(sent[0]).toMatchObject({expectedRevision:2,command:{kind:'submit',text:'中文输入'}});
  });
  it('discards late input and composition events when task/generation/clear changes the mounted input epoch',async()=>{
    const sent:CommandEnvelope[]=[];
    TestBed.configureTestingModule({imports:[ResearchComposer],providers:[{provide:COMPOSITION_BUFFER_MODE,useValue:true},{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(e:CommandEnvelope)=>sent.push(e)}}]});
    const fixture=TestBed.createComponent(ResearchComposer),store=fixture.componentInstance.store,root:HTMLElement=fixture.nativeElement;
    const progress=(g:string)=>({selection:'task' as const,projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:true,projectGeneration:g});
    fixture.componentRef.setInput('snapshot',snapshot(1,{progress:progress('1')}));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    const changeScope=async(change:()=>void)=>{
      const old=root.querySelector<HTMLTextAreaElement>('textarea')!;old.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      change(); // old DOM event still bound to old local epoch.
      old.value='旧输入';old.dispatchEvent(new CompositionEvent('compositionend',{data:'旧输入',bubbles:true}));
      old.dispatchEvent(new Event('input',{bubbles:true}));expect(store.view()!.draft).toBe('');
      fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
      const next=root.querySelector<HTMLTextAreaElement>('textarea')!;expect(next).not.toBe(old);
      // Even an event delivered after the new task DOM is mounted cannot
      // mutate the new task draft or auto-send old text.
      old.value='旧任务迟到事件';old.dispatchEvent(new CompositionEvent('compositionend',{data:'旧任务迟到事件',bubbles:true}));
      old.dispatchEvent(new Event('input',{bubbles:true}));
      expect(store.view()!.draft).toBe('');expect(next.value).toBe('');expect(sent).toHaveLength(0);
    };
    await changeScope(()=>{expect(store.setSnapshot(snapshot(1,{taskId:'next',progress:progress('1')}))).toBe(true);});
    await changeScope(()=>{expect(store.setSnapshot(snapshot(1,{taskId:'next',progress:progress('2')}))).toBe(true);});
    await changeScope(()=>{store.clear();expect(store.setSnapshot(snapshot(1,{taskId:'next',progress:progress('2')}))).toBe(true);});
    const area=root.querySelector<HTMLTextAreaElement>('textarea')!;area.value='当前任务';area.dispatchEvent(new Event('input',{bubbles:true}));
    fixture.detectChanges();root.querySelector<HTMLButtonElement>('button[aria-label="发送"]')!.click();
    expect(sent[0]).toMatchObject({taskId:'next',expectedRevision:1,command:{kind:'submit',text:'当前任务'}});
  });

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

 it('closes the actual popup without moving the textarea caret or swallowing IME and outside focus',async()=>{
  const sent:CommandEnvelope[]=[];TestBed.configureTestingModule({imports:[ResearchComposer],providers:[{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(e:CommandEnvelope)=>sent.push(e)}}]});
  const f=TestBed.createComponent(ResearchComposer),root:HTMLElement=f.nativeElement;f.componentRef.setInput('snapshot',snapshot(1,{models:{choices:[{id:'mock',label:'Configured model'},{id:'second',label:'Other model'}],currentId:'mock',selectable:true}}));f.detectChanges();await f.whenStable();f.detectChanges();
  const area=root.querySelector('textarea')!,trigger=root.querySelector<HTMLButtonElement>('[data-panel-trigger="model"]')!;const popup=()=>root.querySelector<HTMLElement>('.composer-toolbar [role="menu"]');
  const escape=(el:HTMLElement,composing=false)=>{const e=new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true,isComposing:composing});el.dispatchEvent(e);return e;};
  area.value='中文 draft';area.dispatchEvent(new Event('input',{bubbles:true}));f.detectChanges();await f.whenStable();trigger.click();f.detectChanges();expect(popup()).not.toBeNull();
  area.focus();area.setSelectionRange(2,4);expect(escape(area,true).defaultPrevented).toBe(false);f.detectChanges();expect(popup()).not.toBeNull();
  const already=new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true});already.preventDefault();area.dispatchEvent(already);f.detectChanges();expect(popup()).not.toBeNull();
  expect(escape(area).defaultPrevented).toBe(true);f.detectChanges();expect(popup()).toBeNull();expect(document.activeElement).toBe(area);expect([area.selectionStart,area.selectionEnd]).toEqual([2,4]);expect(area.value).toBe('中文 draft');
  trigger.click();f.detectChanges();const item=popup()!.querySelector<HTMLButtonElement>('button')!;item.focus();expect(escape(item).defaultPrevented).toBe(true);f.detectChanges();expect(popup()).toBeNull();expect(document.activeElement).toBe(trigger);
  trigger.click();f.detectChanges();const active=popup()!.querySelector<HTMLButtonElement>('button')!;active.dispatchEvent(new Event('pointerdown',{bubbles:true,cancelable:true}));f.detectChanges();expect(popup()).not.toBeNull();
  const outside=document.createElement('input');document.body.append(outside);try{outside.focus();const e=new Event('pointerdown',{bubbles:true,cancelable:true});outside.dispatchEvent(e);f.detectChanges();expect(e.defaultPrevented).toBe(false);expect(popup()).toBeNull();expect(document.activeElement).toBe(outside);}finally{outside.remove();}
  expect(sent).toEqual([]);
 });
});
