import {computed, inject, Injectable, InjectionToken, type OnDestroy, signal} from '@angular/core';
import {QuickAssistantController} from '../../../../src/quick-assistant-controller.js';
import type {
  QuickAssistantHost, QuickAssistantOperation, QuickAssistantSnapshot,
} from '../../../../src/quick-assistant-contract.js';

/** Owner-provided private port: the component has no RPC discovery or launch power. */
export const QUICK_ASSISTANT_HOST = new InjectionToken<QuickAssistantHost>('Quick Assistant owner');

type Glyph = 'quick-assistant' | 'send' | 'stop' | 'at-sign' | 'add' | 'compose';
export const QUICK_ASSISTANT_GLYPH = new InjectionToken<(name: Glyph) => string>(
  'Quick Assistant glyph resolver', {providedIn: 'root', factory: () => name => 'icons/' + name + '.svg'},
);

const labels = {
  'zh-CN': {
    title: '助手', user: '你的消息', assistant: '助手回复', live: '正在回复',
    new: '新对话', input: '输入消息', placeholder: '问点什么…', reference: '引用',
    attach: '添加附件', context: '上下文', send: '发送', stop: '暂停',
    phase: {unavailable: '暂不可用', opening: '连接中', ready: '就绪', running: '回复中', closing: '关闭中', failed: '连接失败'},
  },
  'en-US': {
    title: 'Assistant', user: 'Your message', assistant: 'Assistant reply', live: 'Live reply',
    new: 'New conversation', input: 'Enter message', placeholder: 'Ask something…', reference: 'Reference',
    attach: 'Attach', context: 'Context', send: 'Send', stop: 'Stop',
    phase: {unavailable: 'Unavailable', opening: 'Connecting', ready: 'Ready', running: 'Replying', closing: 'Closing', failed: 'Connection failed'},
  },
} as const;

/** A form model scoped to one thread. Queued change events from an old textarea
 * cannot update the next thread, including a late compositionend. */
class ThreadDraft {
  constructor(
    readonly thread: string,
    private readonly read: () => string,
    private readonly write: (text: string) => void,
  ) {}
  get text(): string { return this.read(); }
  set text(value: string) { this.write(value); }
}

export type QuickAssistantLocale = keyof typeof labels;

interface Action {
  readonly operation: QuickAssistantOperation;
  readonly icon: string;
  readonly label: string;
  readonly disabled: boolean;
}

/** Provided by each component instance, not a global conversation singleton.
 * All policy, acknowledgement, validation and revision ownership stays in
 * the shared controller. These signals project that state into display data. */
@Injectable()
export class QuickAssistantStore implements OnDestroy {
  private readonly controller = new QuickAssistantController(inject(QUICK_ASSISTANT_HOST));
  private readonly glyph = inject(QUICK_ASSISTANT_GLYPH);
  private readonly language = signal<QuickAssistantLocale>('zh-CN');
  private readonly state = signal(this.project());
  readonly snapshot = computed(() => this.state().snapshot);
  private readonly thread = computed(() => this.snapshot()?.thread);
  private readonly composing = signal(false);
  private readonly number = computed(() => new Intl.NumberFormat(this.language()));
  readonly copy = computed(() => labels[this.language()]);
  readonly editable = computed(() => this.state().editable);
  readonly avatar = this.glyph('quick-assistant');

  readonly phase = computed(() => {
    const snapshot = this.snapshot();
    return snapshot && this.copy().phase[snapshot.phase];
  });
  readonly messages = computed(() => {
    const snapshot = this.snapshot();
    const copy = this.copy();
    return snapshot?.messages.map(message => ({
      text: message.text,
      className: 'qa-message qa-' + message.role,
      label: message.role === 'assistant' ? copy.assistant : copy.user,
    })) ?? [];
  });
  readonly context = computed(() => {
    const usage = this.snapshot()?.context;
    const format = this.number();
    return {
      known: !!usage,
      label: this.copy().context + ' ' + (usage ? format.format(usage.used) + ' / ' + format.format(usage.size) : '— / —'),
      angle: usage ? Math.min(1, usage.used / usage.size) * 360 + 'deg' : null,
    };
  });
  readonly primary = computed<Action>(() => {
    const operation = this.snapshot()?.canStop ? 'stop' : 'send';
    return {
      operation, icon: this.glyph(operation), label: this.copy()[operation],
      disabled: !this.state().controls[operation] || operation === 'send' && this.composing(),
    };
  });
  readonly tools = computed<readonly Action[]>(() => {
    const selection = this.snapshot()?.selection;
    const copy = this.copy(), controls = this.state().controls;
    return [
      {operation: 'reference', icon: this.glyph('at-sign'), label: withCount(copy.reference, selection?.references), disabled: !controls.reference},
      {operation: 'attach', icon: this.glyph('add'), label: withCount(copy.attach, selection?.attachments), disabled: !controls.attach},
      {operation: 'new', icon: this.glyph('compose'), label: copy.new, disabled: !controls.new},
    ];
  });

  /** Stable per thread, not per streaming update. Angular's form value accessor
   * buffers IME composition and this setter rejects retired thread events. */
  readonly editor = computed(() => {
    const thread = this.thread();
    return thread ? [new ThreadDraft(thread, () => this.state().draft, text => {
      if (this.controller.snapshot?.thread !== thread || !this.controller.canEdit) return;
      this.controller.setDraft(text);
      this.refresh();
    })] : [];
  });

  setLocale(locale: QuickAssistantLocale): void { this.language.set(locale); }
  apply(raw: unknown): boolean {
    const oldThread = this.controller.snapshot?.thread;
    if (!this.controller.apply(raw)) return false;
    if (oldThread !== this.controller.snapshot?.thread) this.composing.set(false);
    this.refresh();
    return true;
  }
  composingText(thread: string, active: boolean): void {
    if (this.controller.snapshot?.thread === thread) this.composing.set(active);
  }
  request(operation: QuickAssistantOperation, shown: QuickAssistantSnapshot): boolean {
    if (this.controller.snapshot !== shown || operation === 'send' && this.composing()) return false;
    const accepted = this.controller.request(operation);
    this.refresh();
    return accepted;
  }
  detach(): void {
    this.controller.detach();
    this.composing.set(false);
    this.refresh();
  }
  ngOnDestroy(): void { this.detach(); }
  private project() {
    return {snapshot: this.controller.snapshot, draft: this.controller.draft,
      editable: this.controller.canEdit, controls: {
        send: this.controller.can('send'), stop: this.controller.can('stop'),
        reference: this.controller.can('reference'), attach: this.controller.can('attach'),
        new: this.controller.can('new'),
      }};
  }
  private refresh(): void { this.state.set(this.project()); }
}

function withCount(label: string, count?: number): string {
  return count === undefined ? label : label + ' ' + count;
}
