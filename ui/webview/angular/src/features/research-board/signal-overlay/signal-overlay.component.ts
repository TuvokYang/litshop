import { DOCUMENT } from '@angular/common';
import {
  ChangeDetectionStrategy, Component, DestroyRef, afterNextRender, effect, inject, input, signal, untracked,
} from '@angular/core';
import type { BoardGraphProjection } from '../../../../../src/research-board-shell.js';
import type { BoardStreamRecord } from '../../../../../src/research-board-events.js';
import type { TopologyLayout } from '../../../../../src/topology-layout.js';
import { SignalOverlayStore } from './signal-overlay-store';

@Component({
  selector: 'lit-board-signal-overlay',
  standalone: true,
  providers: [SignalOverlayStore],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './signal-overlay.component.html',
  styleUrl: './signal-overlay.component.css',
  host: { 'aria-hidden': 'true', '(document:visibilitychange)': 'visibilityChanged()' },
})
export class BoardSignalOverlayComponent {
  readonly projection = input.required<BoardGraphProjection>();
  readonly layout = input.required<TopologyLayout>();
  readonly reducedMotion = input(false);
  private readonly systemReduced = signal(false);
  private readonly document = inject(DOCUMENT);
  protected readonly store = inject(SignalOverlayStore);

  constructor() {
    effect(() => {
      const projection = this.projection(), layout = this.layout(), reduced = this.reducedMotion() || this.systemReduced();
      untracked(() => this.store.configure(projection, layout, reduced));
    });
    const destroy = inject(DestroyRef);
    afterNextRender(() => {
      const media = this.document.defaultView?.matchMedia?.('(prefers-reduced-motion: reduce)');
      if (media) {
        const update = () => this.systemReduced.set(media.matches);
        update();
        media.addEventListener('change', update);
        destroy.onDestroy(() => media.removeEventListener('change', update));
      }
      this.visibilityChanged();
    });
  }
  /** Only call for a receipt already admitted in the actual event stream. */
  animate(record: BoardStreamRecord, abort?: AbortSignal): Promise<boolean> {
    this.store.configure(this.projection(), this.layout(), this.reducedMotion() || this.systemReduced());
    return this.store.animate(record, abort);
  }
  protected visibilityChanged(): void { this.store.setVisible(this.document.visibilityState !== 'hidden'); }
}
