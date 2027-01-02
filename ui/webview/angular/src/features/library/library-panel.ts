import { ChangeDetectionStrategy, Component, effect, untracked, inject, input, Input } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';
import type { LibraryHostMessage } from '../../../../src/library-contracts.js';
import { LibraryList } from './library-list';
import { LibraryInspector } from './library-inspector';
import { LibraryStore } from './library-store';

@Component({
  selector: 'lit-library-panel', standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush, providers: [LibraryStore],
  imports: [LibraryList, LibraryInspector], templateUrl: './library-panel.html',
  styles: ':host { display: contents; }',
})
export class LibraryPanel {
  protected readonly store = inject(LibraryStore);
  readonly message = input<LibraryHostMessage | null>(null);
  constructor() {
    effect(() => { const value = this.message(); if (value) untracked(() => this.store.accept(value)); });
  }
  readonly intent = outputFromObservable(this.store.intents);
  @Input() set iconBase(base: string) { this.store.setIconBase(base); }
  applyHostMessage(raw: unknown): boolean { return this.store.accept(raw); }
}
