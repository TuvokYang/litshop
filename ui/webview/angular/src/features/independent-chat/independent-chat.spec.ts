import { TestBed, type ComponentFixture } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { NativeIndependentIntent, NativeIndependentState, NativeIndependentView } from '../../../../src/native-independent-contract.js';
import type { IndependentChatHistory } from '../../../../src/browser-host.js';
import { IndependentChatComponent } from './independent-chat.component';
import { IndependentChatStore } from './independent-chat-store';
import { INDEPENDENT_CHAT_OWNER, type IndependentChatOwnerPort } from './independent-chat-owner';
import { projectIndependentContent } from './independent-chat-content';

const ID = '00000000-0000-4000-8000-000000000111';
const OTHER = '00000000-0000-4000-8000-000000000222';
const ready: NativeIndependentState = {
  phase: 'ready', outcome: 'unspecified', canStart: false, canSend: true, canStop: false,
  canClose: true, archiveFailed: false, workerReaped: false,
};
const running: NativeIndependentState = {
  ...ready, phase: 'running', canSend: false, canStop: true,
};

function history(
  texts: string[] = [],
  options: { id?: string; catalog?: string; count?: number; partial?: boolean } = {},
): IndependentChatHistory {
  const count = options.count ?? texts.length;
  const last = texts.at(-1);
  const chunks = texts.map((text, index) => ({
    messageIndex: index, byteOffset: 0, human: index % 2 === 0, text,
    messageComplete: !(options.partial && index === texts.length - 1),
  }));
  const next = options.partial && last !== undefined
    ? { messageIndex: texts.length - 1, byteOffset: new TextEncoder().encode(last).length }
    : count > texts.length ? { messageIndex: texts.length, byteOffset: 0 } : undefined;
  return {
    summary: { id: options.id ?? ID, title: '真实对话', revision: options.catalog ?? '1', messageCount: count, workspaceReady: true },
    chunks, ...(next ? { next } : {}),
  };
}
function snapshot(revision: number, pages: IndependentChatHistory[] = [history()], state = ready, extra: Partial<NativeIndependentView> = {}): NativeIndependentView {
  return { version: 1, type: 'nativeChat.snapshot', revision, locale: 'zh-CN', state, history: pages, busy: false, ...extra };
}
class Owner implements IndependentChatOwnerPort {
  readonly sent: NativeIndependentIntent[] = [];
  listener: ((raw: unknown) => void) | undefined;
  throwOnSend = false;
  send(message: NativeIndependentIntent): void {
    this.sent.push(message);
    if (this.throwOnSend) throw Error('ambiguous transport');
  }
  subscribe(listener: (raw: unknown) => void): () => void {
    this.listener = listener;
    return () => { this.listener = undefined; };
  }
  push(raw: unknown): void { this.listener?.(raw); }
}
describe('independent owner projection', () => {
  let owner: Owner;
  let store: IndependentChatStore;
  beforeEach(() => {
    owner = new Owner();
    TestBed.configureTestingModule({ providers: [IndependentChatStore, { provide: INDEPENDENT_CHAT_OWNER, useValue: owner }] });
    store = TestBed.inject(IndependentChatStore);
    store.start();
  });
  afterEach(() => TestBed.resetTestingModule());

  it('uses the actual ready handshake; gates native actions and exact old-scope clicks', () => {
    expect(owner.sent).toEqual([{ version: 1, type: 'nativeChat.ready' }]);
    expect(store.dispatch(null, 'send')).toBe(false);
    expect(store.receive(snapshot(1))).toBe(true);
    const old = store.view().scope;
    store.editDraft('first');
    expect(store.dispatch(old, 'send')).toBe(true);
    expect(owner.sent.at(-1)).toEqual({ version: 1, type: 'nativeChat.intent', revision: 1, operation: 'send', text: 'first' });
    // Unchanged replay before the owner busy acknowledgement must not
    // release local admission protection or cause a second dispatch.
    expect(store.receive(snapshot(1))).toBe(true);
    expect(store.dispatch(old, 'send')).toBe(false);
    expect(store.receive(snapshot(1, [history()], ready, { busy: true }))).toBe(true);
    expect(store.receive(snapshot(2, [history(['first'], { catalog: '2' })], running, { clearDraft: 'first' }))).toBe(true);
    expect(store.view().draft).toBe('');
    expect(store.dispatch(old, 'stop')).toBe(false);
    expect(store.dispatch(store.view().scope, 'stop')).toBe(true);
    expect(owner.sent.at(-1)).toEqual({ version: 1, type: 'nativeChat.intent', revision: 2, operation: 'stop' });
    expect(owner.sent.filter(i => i.type === 'nativeChat.intent' && i.operation === 'send')).toHaveLength(1);
  });

  it('preserves an edited draft and rejects late duplicate clear or stale actor snapshots', () => {
    expect(store.receive(snapshot(3))).toBe(true);
    store.editDraft('same');
    expect(store.dispatch(store.view().scope, 'send')).toBe(true);
    store.editDraft('changed');
    store.editDraft('same');
    expect(store.receive(snapshot(4, [history(['same'], { catalog: '2' })], ready, { clearDraft: 'same' }))).toBe(true);
    expect(store.view().draft).toBe('same');
    expect(store.receive(snapshot(4, [history(['same'], { catalog: '2' })], ready, { clearDraft: 'same' }))).toBe(true);
    expect(store.view().draft).toBe('same');
    expect(store.receive(snapshot(3))).toBe(false);
    expect(store.receive(snapshot(5, [history(['same'], { catalog: '2', id: OTHER })]))).toBe(false);
    expect(store.receive(snapshot(5, [history(['same'], { catalog: '1' })]))).toBe(false);
    expect(store.receive(snapshot(4, [history(['same'], { catalog: '2' })], running))).toBe(false);
    expect(store.view().scope?.chatId).toBe(ID);
    expect(store.view().canSendOrStop).toBe(true);
  });

  it('paginates real continued UTF-8 chunks with exact revision and no rewritten prefix', () => {
    const first = history(['中'], { count: 2, partial: true });
    expect(store.receive(snapshot(1, [first]))).toBe(true);
    expect(store.view().messages[0]?.complete).toBe(false);
    expect(store.dispatch(store.view().scope, 'more')).toBe(true);
    expect(owner.sent.at(-1)).toEqual({ version: 1, type: 'nativeChat.intent', revision: 1, operation: 'more' });
    const second: IndependentChatHistory = { summary: first.summary, chunks: [
      { messageIndex: 0, byteOffset: 3, human: true, text: '文', messageComplete: true },
      { messageIndex: 1, byteOffset: 0, human: false, text: 'answer', messageComplete: true },
    ] };
    expect(store.receive(snapshot(2, [first, second]))).toBe(true);
    expect(store.view().messages.map(m => m.text)).toEqual(['中文', 'answer']);
    expect(store.view().moreVisible).toBe(false);
    expect(store.dispatch(store.view().scope, 'more')).toBe(false);
    const rewrite = history(['unrelated', 'answer']);
    expect(store.receive(snapshot(3, [rewrite]))).toBe(false);
    expect(store.view().messages[0]?.text).toBe('中文');
  });

  it('fails closed after an ambiguous send exception and only permits an explicit refresh', () => {
    store.receive(snapshot(1));
    store.editDraft('keep me');
    owner.throwOnSend = true;
    expect(store.dispatch(store.view().scope, 'send')).toBe(false);
    expect(store.view().draft).toBe('keep me');
    expect(store.view().canSendOrStop).toBe(false);
    expect(store.view().canRefresh).toBe(true);
    expect(store.dispatch(store.view().scope, 'send')).toBe(false);
    owner.throwOnSend = false;
    expect(store.dispatch(store.view().scope, 'refresh')).toBe(true);
    expect(store.receive(snapshot(2))).toBe(true);
    expect(store.view().draft).toBe('keep me');
    expect(owner.sent.filter(i => i.type === 'nativeChat.intent' && i.operation === 'send')).toHaveLength(1);
  });
});

describe('independent chat component', () => {
  let owner: Owner;
  let fixture: ComponentFixture<IndependentChatComponent>;
  let store: IndependentChatStore;
  async function settle(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
    fixture.detectChanges();
  }
  beforeEach(async () => {
    owner = new Owner();
    await TestBed.configureTestingModule({
      imports: [IndependentChatComponent],
      providers: [{ provide: INDEPENDENT_CHAT_OWNER, useValue: owner }],
    }).compileComponents();
    fixture = TestBed.createComponent(IndependentChatComponent);
    store = fixture.debugElement.injector.get(IndependentChatStore);
    await settle();
  });
  afterEach(() => fixture.destroy());

  function input(): HTMLTextAreaElement { return fixture.nativeElement.querySelector('textarea')!; }
  function button(label: string): HTMLButtonElement { return fixture.nativeElement.querySelector(`button[aria-label="${label}"]`)!; }

  it('keeps the same textarea and focus on polling; respects IME and real pause operation', async () => {
    owner.push(snapshot(1));
    await settle();
    const textarea = input();
    textarea.focus();
    textarea.value = 'draft';
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
    textarea.setSelectionRange(1, 3);
    await settle();
    owner.push(snapshot(2));
    await settle();
    expect(input()).toBe(textarea);
    expect(fixture.nativeElement.ownerDocument.activeElement).toBe(textarea);
    expect([textarea.selectionStart, textarea.selectionEnd, store.view().draft]).toEqual([1, 3, 'draft']);
    textarea.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, isComposing: true, bubbles: true }));
    expect(owner.sent).toHaveLength(1);
    textarea.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
    textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }));
    expect(owner.sent.at(-1)).toMatchObject({ type: 'nativeChat.intent', operation: 'send', revision: 2 });
    owner.push(snapshot(3, [history(['draft'], { catalog: '2' })], { ...running, activeText: 'live' }, { clearDraft: 'draft' }));
    await settle();
    expect(input()).toBe(textarea);
    expect(textarea.value).toBe('');
    button('暂停').click();
    expect(owner.sent.at(-1)).toMatchObject({ type: 'nativeChat.intent', operation: 'stop', revision: 3 });
  });

  it('renders shared structured Markdown without script or external resource creation', async () => {
    owner.push(snapshot(1, [history(['user', '**bold** [link](https://example.invalid) ![remote](https://example.invalid/i.png) <script>alert(1)</script><img src="https://example.invalid/x" onerror="alert(1)">'])]));
    await settle();
    const body = fixture.nativeElement.querySelector('.message.api-result .message-body') as HTMLElement;
    expect(body.querySelector('strong')?.textContent).toBe('bold');
    expect(body.querySelector('a,img,script,iframe,object')).toBeNull();
    expect(body.textContent).toContain('link');
    expect(body.textContent).toContain('remote');
    const oversized = 'x'.repeat(256 * 1024 + 1);
    expect(projectIndependentContent(oversized).blocks).toEqual([{kind:'literal',runs:[{style:'plain',text:oversized}]}]);
  });
});
