import { DestroyRef, Injectable, computed, inject, signal } from '@angular/core';
import {
  decodeNativeIndependentIntent, decodeNativeIndependentView, validNativeInput,
  type NativeIndependentIntent, type NativeIndependentState, type NativeIndependentView,
} from '../../../../src/native-independent-contract.js';
import { appendStandaloneHistory, type StandaloneHistory } from '../../../../src/chat-history-assembly.js';
import { INDEPENDENT_CHAT_OWNER, INDEPENDENT_CHAT_GLYPH } from './independent-chat-owner';
import { projectIndependentContent } from './independent-chat-content';

type Operation = Extract<NativeIndependentIntent, { type: 'nativeChat.intent' }>['operation'];
export interface IndependentScope {
  readonly chatId: string;
  readonly catalogRevision: string;
  readonly revision: number;
}
interface Pending {
  readonly scope: IndependentScope;
  readonly operation: Operation;
  readonly text?: string;
  readonly edit: number;
  readonly uncertain: boolean;
  readonly acknowledged: boolean;
}
const labels = (en: boolean) => en ? {
  title: 'New conversation', workspaceUnavailable: 'Workspace unavailable', refresh: 'Refresh conversation history',
  connect: 'Connect', close: 'Close', send: 'Send', stop: 'Pause', enter: 'Conversation input',
  placeholder: 'Enter message', empty: 'No saved conversation messages', user: 'User message', api: 'API response',
  partial: 'Message continues in the next page', live: 'Live response',
  livePartial: 'Partial live preview; full record after completion', more: 'Load more history',
  noOwner: 'Connect an Agent in the desktop app', loading: 'Waiting for conversation history',
  hint: 'Ctrl+Enter to send', pending: 'Awaiting owner result', uncertain: 'Delivery uncertain; do not resend automatically',
} : {
  title: '新对话', workspaceUnavailable: '工作区失联', refresh: '刷新对话记录',
  connect: '连接', close: '关闭', send: '发送', stop: '暂停', enter: '对话输入',
  placeholder: '输入消息', empty: '还没有对话记录', user: '用户消息', api: 'API 回复',
  partial: '此消息尚未加载完整', live: '正在回复',
  livePartial: '预览部分内容，完整记录完成后查看', more: '加载后续记录',
  noOwner: '在桌面端连接 Agent', loading: '正在等待对话记录',
  hint: 'Ctrl+Enter 发送', pending: '等待操作结果', uncertain: '操作结果未确认，请勿自动重发',
};

function phase(state: NativeIndependentState, en: boolean): string {
  if (state.archiveFailed) return en ? 'History write failed; do not resend' : '记录失败，请勿重发';
  if (state.outcome === 'cancelled' || state.outcome === 'cancelled_before_dispatch') return en ? 'Paused' : '已暂停';
  const table = {
    disconnected: ['未连接', 'Disconnected'], opening: ['连接中', 'Connecting'], ready: ['就绪', 'Ready'],
    running: ['运行中', 'Running'], closing: ['关闭中', 'Closing'], closed: ['已关闭', 'Closed'], failed: ['失败', 'Failed'],
  } as const;
  return table[state.phase][en ? 1 : 0];
}
function summaryKey(history: StandaloneHistory): string {
  const s = history.summary;
  return JSON.stringify([s.id, s.revision, s.title, s.messageCount, s.workspaceReady]);
}
function cursorKey(history: StandaloneHistory): string {
  return JSON.stringify([history.next?.messageIndex, history.next?.byteOffset]);
}
function sameHistory(a: StandaloneHistory, b: StandaloneHistory): boolean {
  return summaryKey(a) === summaryKey(b) && cursorKey(a) === cursorKey(b)
    && a.messages.length === b.messages.length && a.messages.every((old, index) => {
      const next = b.messages[index];
      return next && old.messageIndex === next.messageIndex && old.human === next.human
        && old.text === next.text && old.complete === next.complete;
    });
}
function historyCanExtend(a: StandaloneHistory, b: StandaloneHistory): boolean {
  if (summaryKey(a) !== summaryKey(b) || b.messages.length < a.messages.length) return false;
  if (!a.next) return sameHistory(a, b);
  return a.messages.every((old, index) => {
    const next = b.messages[index];
    return !!next && old.messageIndex === next.messageIndex && old.human === next.human
      && (old.complete ? next.complete && old.text === next.text : next.text.startsWith(old.text));
  });
}
function stateKey(s: NativeIndependentState): string {
  return JSON.stringify([
    s.phase, s.outcome, s.canStart, s.canSend, s.canStop, s.canClose, s.archiveFailed,
    s.workerReaped, s.activeText, s.previewTruncated,
  ]);
}
function sameScope(a: IndependentScope, b: IndependentScope): boolean {
  return a.chatId === b.chatId && a.catalogRevision === b.catalogRevision && a.revision === b.revision;
}

@Injectable()
export class IndependentChatStore {
  private readonly owner = inject(INDEPENDENT_CHAT_OWNER, { optional: true });
  private readonly destroy = inject(DestroyRef);
  private readonly glyph = inject(INDEPENDENT_CHAT_GLYPH, { optional: true }) ?? ((name: string) => './icons/' + name + '.svg');
  private readonly native = signal<NativeIndependentView | null>(null);
  private readonly history = signal<StandaloneHistory | null>(null);
  private readonly draft = signal('');
  private readonly pending = signal<Pending | null>(null);
  private readonly generation = signal(0);
  private readonly ownerUnavailable = signal(false);
  private edit = 0;
  private started = false;
  private destroyed = false;
  private composing = false;
  private scrollTop = 0;
  private nearBottom = true;
  private appliedRender = -1;
  private resetScroll = true;
  private readonly formatted = computed(() => this.history()?.messages.map(message => ({
    ...message, content: projectIndependentContent(message.text),
  })) ?? []);
  private readonly liveText = computed(() => {
    const text = this.native()?.state.activeText;
    return text ? projectIndependentContent(text) : null;
  });
  readonly view = computed(() => {
    const native = this.native(), history = this.history(), pending = this.pending();
    const text = this.draft();
    const en = native?.locale === 'en-US';
    const t = labels(en);
    const state = native?.state;
    const connected = !!this.owner && !this.ownerUnavailable();
    const ready = !!native && !!history && connected;
    const busy = !!native?.busy || !!pending;
    const readOnly = !ready || !!state?.archiveFailed;
    return {
      t, connected, ready, readOnly, busy,
      renderGeneration: this.generation(),
      scope: native && history ? {
        chatId: history.summary.id, catalogRevision: history.summary.revision, revision: native.revision,
      } : null,
      title: history?.summary.title || t.title,
      workspace: history?.summary.workspaceReady ? 'workspace/' : t.workspaceUnavailable,
      messages: this.formatted(),
      live: this.liveText(),
      previewTruncated: !!state?.previewTruncated,
      moreVisible: !!history?.next,
      canMore: ready && !!history?.next && !busy,
      // Refresh is the only explicitly allowed read-only recovery after a
      // transport throw; no failed control intent is ever replayed.
      canRefresh: ready && !native?.busy && (!pending || pending.uncertain),
      canConnectOrClose: ready && !busy && !!(state?.canStart || state?.canClose),
      connectionOperation: state?.canStart ? 'start' as const : 'close' as const,
      connectionLabel: state?.canStart ? t.connect : t.close,
      sendOperation: state?.canStop ? 'stop' as const : 'send' as const,
      sendLabel: state?.canStop ? t.stop : t.send,
      sendIcon: this.glyph(state?.canStop ? 'stop' : 'send'),
      chatIcon: this.glyph('chat'), folderIcon: this.glyph('folder'), refreshIcon: this.glyph('refresh'),
      canSendOrStop: ready && !busy && !!(state?.canStop || (state?.canSend && validNativeInput(text))),
      draft: text,
      hint: ready && state?.canSend ? t.hint : '',
      phase: state ? phase(state, en) : '',
      feedback: pending?.uncertain ? t.uncertain : pending ? t.pending : '',
    };
  });

  constructor() {
    this.destroy.onDestroy(() => {
      this.destroyed = true;
      this.native.set(null);
      this.history.set(null);
      this.pending.set(null);
      this.draft.set('');
    });
  }

  start(): void {
    if (this.started || !this.owner || this.destroyed) return;
    this.started = true;
    const unsubscribe = this.owner.subscribe(raw => { if (!this.destroyed) this.receive(raw); });
    this.destroy.onDestroy(unsubscribe);
    try { this.owner.send({ version: 1, type: 'nativeChat.ready' }); }
    catch { this.ownerUnavailable.set(true); }
  }

  receive(raw: unknown): boolean {
    if (this.destroyed) return false;
    const next = decodeNativeIndependentView(raw);
    if (!next) return false;
    const old = this.native(), previous = this.history();
    if (old && (next.revision < old.revision || next.locale !== old.locale)) return false;
    let combined: StandaloneHistory | undefined;
    try { for (const page of next.history) combined = appendStandaloneHistory(combined, page); }
    catch { return false; }
    if (!combined) return false;
    if (previous && (combined.summary.id !== previous.summary.id
      || BigInt(combined.summary.revision) < BigInt(previous.summary.revision)
      || combined.summary.messageCount < previous.summary.messageCount)) return false;
    if (previous && combined.summary.revision === previous.summary.revision
      && !historyCanExtend(previous, combined)) return false;
    const pending = this.pending();
    if (old && previous && next.revision === old.revision) {
      // Same-view revision can change busy on the native bridge, but cannot
      // rewrite history, capabilities or the active response. A late busy
      // replay after a finished request cannot relock the input.
      if (!sameHistory(previous, combined) || stateKey(old.state) !== stateKey(next.state)) return false;
      if (next.busy && !old.busy && !pending) return false;
    }

    if (next.busy && pending && !pending.acknowledged
      && pending.scope.chatId === combined.summary.id && next.revision >= pending.scope.revision) {
      this.pending.set({ ...pending, acknowledged: true });
    }
    if (!next.busy && pending && pending.scope.chatId === combined.summary.id
      && (next.revision > pending.scope.revision || pending.acknowledged)) {
      if (pending.operation === 'send' && next.clearDraft === pending.text
        && this.edit === pending.edit && this.draft() === pending.text) {
        this.draft.set('');
        this.edit++;
      }
      this.pending.set(null);
    }
    this.native.set(next);
    if (!previous || !sameHistory(previous, combined)) this.history.set(combined);
    this.ownerUnavailable.set(false);
    this.generation.update(value => value + 1);
    return true;
  }

  editDraft(text: string): void {
    if (this.view().readOnly) return;
    if (this.draft() !== text) {
      this.draft.set(text);
      this.edit++;
    }
  }
  composition(active: boolean): void { this.composing = active; }

  dispatch(scope: IndependentScope | null, operation: Operation): boolean {
    const native = this.native(), history = this.history(), owner = this.owner;
    if (!scope || !native || !history || !owner || this.destroyed || this.ownerUnavailable() || native.busy) return false;
    const current = { chatId: history.summary.id, catalogRevision: history.summary.revision, revision: native.revision };
    if (!sameScope(scope, current)) return false;
    const pending = this.pending();
    if (pending && !(pending.uncertain && operation === 'refresh')) return false;
    const state = native.state;
    const text = operation === 'send' ? this.draft() : undefined;
    const permitted = operation === 'start' ? state.canStart
      : operation === 'send' ? state.canSend && !this.composing && validNativeInput(text)
      : operation === 'stop' ? state.canStop
      : operation === 'close' ? state.canClose
      : operation === 'more' ? !!history.next
      : operation === 'refresh';
    if (!permitted) return false;
    const message = decodeNativeIndependentIntent({
      version: 1, type: 'nativeChat.intent', revision: current.revision, operation,
      ...(text === undefined ? {} : { text }),
    });
    if (!message) return false;
    const task: Pending = { scope: current, operation, edit: this.edit, uncertain: false, acknowledged: false, ...(text === undefined ? {} : { text }) };
    this.pending.set(task);
    try { owner.send(message); return true; }
    catch {
      // An exception cannot prove that the owner did not receive it. The
      // draft remains intact, and no subsequent snapshot replays this action.
      if (this.pending() === task) this.pending.set({ ...task, uncertain: true });
      return false;
    }
  }

  keydown(scope: IndependentScope | null, event: KeyboardEvent): void {
    if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey)
      || event.isComposing || this.composing) return;
    event.preventDefault();
    this.dispatch(scope, 'send');
  }

  recordScroll(viewport: HTMLElement): void {
    this.scrollTop = viewport.scrollTop;
    this.nearBottom = viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop < 48;
  }

  /** Native viewport lifecycle only; never remount input or mutate history. */
  reconcileScroll(viewport: HTMLElement, render: number): void {
    if (this.appliedRender === render) return;
    this.appliedRender = render;
    if ((this.resetScroll || this.nearBottom) && !this.history()?.next) {
      viewport.scrollTop = viewport.scrollHeight;
    } else if (!this.resetScroll) {
      viewport.scrollTop = this.scrollTop;
    }
    this.resetScroll = false;
    this.recordScroll(viewport);
  }
}
