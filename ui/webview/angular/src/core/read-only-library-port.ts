import { DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import { BrowserReadHost, type BrowserCapabilities, type LibraryPage } from '../../../src/browser-host.js';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibrarySnapshot, type LibraryItemSummary } from '../../../src/library-contracts.js';
import type { LibraryOwnerPort } from './library-owner';

export const BROWSER_READ_HOST = new InjectionToken<BrowserReadHost>('Reviewed same-origin preview read host', {
  providedIn: 'root', factory: () => new BrowserReadHost(),
});

/** This adapter is only selected by the fixed owner-served preview entry.
 * All reads remain in the existing real, bounded BrowserReadHost protocol.
 * No write, attachment open or agent operation is exposed by this port. */
@Injectable({ providedIn: 'root' })
export class ReadOnlyLibraryPort implements LibraryOwnerPort {
  private readonly backend = inject(BROWSER_READ_HOST);
  private readonly destroy = inject(DestroyRef);
  private readonly state = signal<'idle' | 'loading' | 'ready' | 'error'>('idle');
  readonly status = this.state.asReadonly();
  private listener?: (message: unknown) => void;
  private page?: LibraryPage;
  private caps?: BrowserCapabilities;
  private snapshot?: LibrarySnapshot;
  private revision = 0;
  private active?: AbortController;
  private closed = false;
  private started = false;
  constructor() {
    this.destroy.onDestroy(() => this.close());
  }
  subscribe(listener: (message: unknown) => void): () => void {
    if (this.closed || this.listener) throw new Error('Preview port already has an owner');
    this.listener = listener;
    return () => this.close();
  }
  send(message: LibraryIntent | { version: 1; type: 'library.ready' }): void {
    if (this.closed || !this.listener) return;
    if (message.type === 'library.ready') {
      if (this.started) return;
      this.started = true;
      this.work(async signal => {
        const caps = await this.backend.capabilities(signal);
        if (!this.current(signal)) return;
        this.caps = caps;
        await this.loadPage(signal);
      });
      return;
    }
    if (!this.snapshot) return;
    const command = matchLibraryIntent(this.snapshot, message);
    if (!command) return;
    switch (command.kind) {
      case 'search':
        this.work(signal => this.loadPage(signal, undefined, command.query.trim() || undefined));
        break;
      case 'load_more': {
        const token = this.page?.nextToken;
        if (token) this.work(signal => this.loadPage(signal, token, this.page?.query));
        break;
      }
      case 'select_item': {
        const row = this.snapshot.items.find(item => item.id === command.itemId && item.revision === command.expectedRevision);
        if (row) this.work(signal => this.select(signal, row));
        break;
      }
      // Existing preview has no metadata writer.
      case 'review_field': break;
    }
  }
  private work(action: (signal: AbortSignal) => Promise<void>): void {
    this.active?.abort();
    const request = this.active = new AbortController();
    this.state.set('loading');
    void action(request.signal).then(() => {
      if (this.current(request.signal)) this.state.set('ready');
    }, () => {
      if (this.current(request.signal)) this.state.set('error');
    });
  }
  private current(signal: AbortSignal): boolean {
    return !this.closed && this.active?.signal === signal && !signal.aborted;
  }
  private async loadPage(signal: AbortSignal, token?: string, query?: string): Promise<void> {
    // Retire previous page authority synchronously before the real owner
    // advances its cursor. Loading is reported separately, never fake zero.
    this.snapshot = undefined;
    this.page = undefined;
    this.publish({ version: 1, type: 'library.clear' });
    const page = await this.backend.library(signal, token, query);
    if (!this.current(signal)) return;
    this.page = page;
    const item = page.items[0];
    if (item) await this.select(signal, item);
    else this.project();
  }
  private async select(signal: AbortSignal, row: LibraryItemSummary): Promise<void> {
    const response = await this.backend.selectItem(row, signal);
    if (!this.current(signal)) return;
    if (response.type !== 'library.snapshot' || !response.snapshot.detail) throw Error('Missing owner detail');
    this.project(response.snapshot.detail, response.snapshot.locale);
  }
  private project(detail?: LibrarySnapshot['detail'], locale: LibrarySnapshot['locale'] = 'zh-CN'): void {
    if (!this.page || !this.caps) throw Error('No active owner page');
    const snapshot: LibrarySnapshot = {
      viewRevision: ++this.revision, locale, mode: 'list_detail',
      items: this.page.items, selectedItemId: detail?.summary.id, detail,
      canSelect: true, canSearch: this.caps.libraryMetadataSearch === true,
      ...(this.page.query !== undefined ? { query: this.page.query } : {}),
      hasMore: this.page.nextToken !== undefined, canReviewMetadata: false, pageListing: true,
    };
    // Reuse existing strict host contract, don't invent UI-specific permission.
    const message = decodeLibraryHostMessage({ version: 1, type: 'library.snapshot', snapshot });
    if (!message) throw Error('Invalid scoped library projection');
    this.snapshot = snapshot;
    this.publish(message);
  }
  private publish(message: LibraryHostMessage): void { this.listener?.(message); }
  private close(): void {
    if (this.closed) return;
    this.closed = true;
    this.active?.abort();
    this.snapshot = undefined;
    this.page = undefined;
    this.listener = undefined;
  }
}
