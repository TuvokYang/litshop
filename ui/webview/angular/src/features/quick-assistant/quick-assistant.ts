import {
  afterRenderEffect, ChangeDetectionStrategy, Component, effect, ElementRef, inject, input, viewChild,
} from '@angular/core';
import {Icon, IconButton} from '../../shared/icon/icon.js';
import {COMPOSITION_BUFFER_MODE, FormsModule} from '@angular/forms';
import type {QuickAssistantSnapshot} from '../../../../src/quick-assistant-contract.js';
import {QuickAssistantStore, type QuickAssistantLocale} from './quick-assistant-store.js';

@Component({
  selector: 'lit-quick-assistant',
  standalone: true,
  imports: [FormsModule, Icon, IconButton],
  providers: [QuickAssistantStore, {provide: COMPOSITION_BUFFER_MODE, useValue: true}],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './quick-assistant.html',
  styles: ':host { display: block; height: 100%; min-height: 0; min-width: 0; }',
})
export class QuickAssistant {
  readonly locale = input<QuickAssistantLocale>('zh-CN');
  protected readonly store = inject(QuickAssistantStore);
  private readonly history = viewChild<ElementRef<HTMLElement>>('history');
  private followTail = true;
  private lastHistory?: HTMLElement;

  constructor() {
    effect(() => this.store.setLocale(this.locale()));
    // Scroll geometry is the only imperative view operation. No transcript
    // derivation, DOM reconstruction or business decisions occur here.
    afterRenderEffect({
      earlyRead: () => {
        const element = this.history()?.nativeElement;
        const snapshot = this.store.snapshot();
        const following = this.followTail || element !== this.lastHistory;
        this.lastHistory = element;
        return element && snapshot && following ? {element, end: element.scrollHeight} : null;
      },
      write: read => {
        const position = read();
        if (position) { this.followTail = true; position.element.scrollTop = position.end; }
      },
    });
  }

  applyHostSnapshot(raw: unknown): boolean { return this.store.apply(raw); }
  detach(): void { this.store.detach(); }
  protected onScroll(element: HTMLElement): void {
    this.followTail = element.scrollHeight - element.clientHeight - element.scrollTop < 30;
  }
  protected onKeydown(event: KeyboardEvent, shown: QuickAssistantSnapshot): void {
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.isComposing &&
        event.keyCode !== 229 && this.store.request('send', shown)) event.preventDefault();
  }
}
