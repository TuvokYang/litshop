import {TestBed} from '@angular/core/testing';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import type {QuickAssistantIntent, QuickAssistantSnapshot} from '../../../../src/quick-assistant-contract.js';
import {QuickAssistant} from './quick-assistant.js';
import {QUICK_ASSISTANT_HOST} from './quick-assistant-store.js';

const binding = 'quick-test-binding-001', thread = 'quick-test-thread-0001';
function snapshot(revision: number, overrides: Partial<QuickAssistantSnapshot> = {}): QuickAssistantSnapshot {
  return {version: 1, type: 'quickAssistant.snapshot', binding, thread, revision, phase: 'ready',
    canSend: true, canStop: false, canNew: true, canReference: true, canAttach: true, messages: [], ...overrides};
}
function opening(revision: number): QuickAssistantSnapshot {
  return snapshot(revision, {phase: 'opening', canSend: false, canNew: false, canReference: false, canAttach: false});
}
function setup() {
  const intents: QuickAssistantIntent[] = [];
  TestBed.configureTestingModule({
    imports: [QuickAssistant],
    providers: [{provide: QUICK_ASSISTANT_HOST, useValue: {binding, dispatch: (intent: QuickAssistantIntent) => intents.push(intent)}}],
  });
  const fixture = TestBed.createComponent(QuickAssistant);
  const root: HTMLElement = fixture.nativeElement;
  const apply = async (raw: unknown) => {
    const accepted = fixture.componentInstance.applyHostSnapshot(raw);
    await fixture.whenStable();
    return accepted;
  };
  const editor = () => root.querySelector('textarea')!;
  const enter = (field: HTMLTextAreaElement, value: string) => {
    field.value = value;
    field.dispatchEvent(new Event('input', {bubbles: true}));
  };
  const submit = () => root.querySelector<HTMLButtonElement>('.qa-input-box > button')!;
  return {fixture, root, intents, apply, editor, enter, submit};
}

describe('QuickAssistant with its private owner', () => {
  let test: ReturnType<typeof setup>;
  beforeEach(() => { test = setup(); });
  afterEach(() => TestBed.resetTestingModule());

  it('renders only valid snapshots and treats every message as text', async () => {
    expect(await test.apply({...snapshot(1), binding: 'another-binding-0001'})).toBe(false);
    expect(test.root.querySelector('textarea')).toBeNull();
    expect(await test.apply(snapshot(1, {messages: [{role: 'assistant', text: '<b>literal</b>'}]}))).toBe(true);
    expect(test.root.querySelector('article')?.textContent).toBe('<b>literal</b>');
    expect(test.root.querySelector('article b')).toBeNull();
    expect(test.root.querySelector('.qa-context')?.getAttribute('aria-label')).toBe('上下文 — / —');
    expect(await test.apply(snapshot(1))).toBe(false);
    expect(test.root.querySelector('article')?.textContent).toBe('<b>literal</b>');
  });

  it('keeps the same focused textarea through opening → ready and admits one send', async () => {
    await test.apply(opening(1));
    const field = test.editor();
    field.focus();
    test.enter(field, '未完成的问题');
    await test.fixture.whenStable();
    expect(test.submit().disabled).toBe(true);
    await test.apply(snapshot(2));
    expect(test.editor()).toBe(field);
    expect(field.ownerDocument.activeElement).toBe(field);
    expect(field.value).toBe('未完成的问题');
    expect(test.submit().disabled).toBe(false);
    expect(test.root.querySelector('.qa-actions button[aria-label="发送"]')).toBeNull();

    test.submit().click();
    test.submit().click();
    await test.fixture.whenStable();
    expect(test.intents).toHaveLength(1);
    expect(test.intents[0]).toMatchObject({binding, thread, revision: 2, request: 1, operation: 'send', text: field.value});
    expect(field.readOnly).toBe(true);
    await test.apply(snapshot(3, {ack: {request: 1, accepted: false}}));
    expect(field.value).toBe('未完成的问题');
    test.submit().click();
    await test.apply(snapshot(4, {ack: {request: 2, accepted: true}}));
    expect(field.value).toBe('');
    expect(test.intents).toHaveLength(2);
  });

  it('does not send during IME composition and never carries a draft to a new thread', async () => {
    await test.apply(snapshot(1));
    const oldField = test.editor();
    oldField.dispatchEvent(new Event('compositionstart'));
    test.enter(oldField, '中文');
    oldField.dispatchEvent(new KeyboardEvent('keydown', {bubbles: true, key: 'Enter', ctrlKey: true, isComposing: true}));
    expect(test.intents).toHaveLength(0);
    oldField.dispatchEvent(new Event('compositionend'));
    await test.fixture.whenStable();
    expect(test.submit().disabled).toBe(false);

    await test.apply(snapshot(2, {thread: 'next-test-thread-0002'}));
    expect(test.editor()).not.toBe(oldField);
    test.enter(oldField, '旧输入框');
    expect(test.editor().value).toBe('');
    expect(test.submit().disabled).toBe(true);
    test.fixture.componentInstance.detach();
    expect(await test.apply(snapshot(3))).toBe(false);
    expect(test.root.querySelector('textarea')).toBeNull();
  });

  it('keeps avatar, compact action order and live stop inside composer; exact reply and tool actions never become completion cards',async()=>{
    const {root,fixture,apply,editor,enter,intents}=test;
    const label=(name:string)=>root.querySelector<HTMLButtonElement>('button[aria-label="'+name+'"]');
    const committed:QuickAssistantSnapshot['messages']=[{role:'user',text:'Question'},{role:'assistant',text:'<script>not executable</script>'}];
    await apply(snapshot(1,{messages:committed}));
    expect(root.querySelectorAll('.qa-history article')).toHaveLength(2);
    expect(root.querySelector('[aria-label="助手回复"]')?.textContent).toBe('<script>not executable</script>');
    expect(root.querySelector('.qa-history script')).toBeNull();
    expect([...root.querySelectorAll('.qa-actions button')].map(node=>node.getAttribute('aria-label'))).toEqual(['引用','添加附件','新对话']);
    expect(root.querySelector('.qa-header [aria-label="新对话"],.qa-actions [aria-label="发送"]')).toBeNull();
    expect(root.querySelector('.qa-avatar img')?.getAttribute('src')).toMatch(/icons\/quick-assistant\.svg$/);
    expect(root.querySelector('.qa-input-box [aria-label="发送"]')).toBe(label('发送'));
    enter(editor(),'Ask');await fixture.whenStable();label('发送')!.click();
    await apply(snapshot(2,{messages:[...committed,{role:'user',text:'Ask'}],phase:'running',canSend:false,canStop:true,canNew:false,canAttach:false,canReference:false,
      activeText:'Actual progress',context:{used:0,size:32768},ack:{request:1,accepted:true}}));
    expect(root.querySelector('[aria-label="正在回复"]')?.textContent).toBe('Actual progress');
    expect(root.querySelector('[aria-label="助手回复"]')?.textContent).toBe('<script>not executable</script>');
    expect(root.querySelector('.qa-context')?.getAttribute('aria-label')).toBe('上下文 0 / 32,768');
    expect(root.querySelector('.qa-context-known')).not.toBeNull();
    expect(label('新对话')?.disabled).toBe(true);expect(label('引用')?.disabled).toBe(true);expect(label('添加附件')?.disabled).toBe(true);
    expect(label('发送')).toBeNull();
    expect(root.querySelector('.qa-input-box [aria-label="暂停"]')).toBe(label('暂停'));
    const stop=label('暂停')!;stop.click();stop.click();
    expect(intents.map(i=>[i.operation,i.revision,i.request])).toEqual([['send',1,1],['stop',2,2]]);
    // Genuine settlement does not insert a completion card or permit the
    // detached rendered Stop to target a later round.
    expect(fixture.componentInstance.applyHostSnapshot(snapshot(3,{ack:{request:2,accepted:true},messages:[...committed,{role:'user',text:'Ask'},{role:'assistant',text:'Final reply'}]}))).toBe(true);
    stop.click();await fixture.whenStable();expect(intents).toHaveLength(2);
    expect(root.querySelector('[aria-label="正在回复"]')).toBeNull();
    expect([...root.querySelectorAll('[aria-label="助手回复"]')].at(-1)?.textContent).toBe('Final reply');
    expect(root.querySelector('.completion,.api-result-card')).toBeNull();
    label('引用')!.click();expect(intents[2]).toEqual({version:1,type:'quickAssistant.intent',binding,thread,revision:3,request:3,operation:'reference'});
    await apply(snapshot(4,{ack:{request:3,accepted:true}}));
    label('添加附件')!.click();expect(intents[3]).toEqual({version:1,type:'quickAssistant.intent',binding,thread,revision:4,request:4,operation:'attach'});
    await apply(snapshot(5,{ack:{request:4,accepted:true}}));
    label('新对话')!.click();expect(intents[4]).toEqual({version:1,type:'quickAssistant.intent',binding,thread,revision:5,request:5,operation:'new'});
    await apply(snapshot(6,{thread:'new-actual-thread-0002',ack:{request:5,accepted:true}}));
    expect(editor().value).toBe('');
  });

  it('rejects an outdated rendered button instead of sending with newer authority', async () => {
    await test.apply(snapshot(5));
    test.enter(test.editor(), '一次');
    await test.fixture.whenStable();
    expect(test.fixture.componentInstance.applyHostSnapshot(snapshot(6))).toBe(true);
    // Projection changed but its template event context is still revision 5.
    test.submit().click();
    await test.fixture.whenStable();
    expect(test.intents).toHaveLength(0);
    test.submit().click();
    expect(test.intents[0]?.revision).toBe(6);
  });
});

describe('private owner mount', () => {
  it('mounts independently, routes to its supplied binding, and retires exactly once', async () => {
    const {mountQuickAssistant} = await import('./mount-quick-assistant.js');
    const {vi} = await import('vitest');
    const element = document.createElement('div');
    const ownerContent = document.createElement('span');
    ownerContent.textContent = 'owner-owned content';
    element.append(ownerContent);
    document.body.append(element);
    const dispatched: QuickAssistantIntent[] = [];
    const view = await mountQuickAssistant(element, {binding, dispatch: intent => { dispatched.push(intent); }}, {locale: 'en-US'});
    try {
      expect(view.applyHostSnapshot(snapshot(1))).toBe(true);
      await vi.waitFor(() => expect(element.querySelector('textarea')?.getAttribute('aria-label')).toBe('Enter message'));
      const input = element.querySelector('textarea')!;
      input.value = 'question';
      input.dispatchEvent(new Event('input', {bubbles: true}));
      const send = element.querySelector<HTMLButtonElement>('.qa-input-box > button')!;
      await vi.waitFor(() => expect(send.disabled).toBe(false));
      send.click();
      expect(dispatched).toHaveLength(1);
      expect(dispatched[0]).toMatchObject({binding, thread, operation: 'send', text: 'question'});
      view.destroy();
      expect(view.applyHostSnapshot(snapshot(2))).toBe(false);
      expect(element.querySelector('textarea')).toBeNull();
      expect(element.querySelector('lit-quick-assistant')).toBeNull();
      expect(element.firstElementChild).toBe(ownerContent);
      expect(element.isConnected).toBe(true);
      view.destroy();
      expect(element.childElementCount).toBe(1);
    } finally { view.destroy(); element.remove(); }
  });
});
