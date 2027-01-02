import { DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import { BrowserReadHost, previewErrorCategory, type BrowserCapabilities, type LibraryPage, type SealedResultLibraryPage } from '../../../src/browser-host.js';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibrarySnapshot, type LibraryItemSummary } from '../../../src/library-contracts.js';
import type { LibraryOwnerPort } from './library-owner';

export interface LibraryPortSelection {
  restoreToken?: string;
  itemId?: string;
  sealedResults?: true;
}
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
  private readonly errorState = signal<ReturnType<typeof previewErrorCategory> | 'library-reload-reset' | null>(null);
  readonly error = this.errorState.asReadonly();
  private readonly resultState = signal<{ root: boolean; unverified?: number }>({ root: false });
  readonly result = this.resultState.asReadonly();
  private listener?: (message: unknown) => void;
  private page?: LibraryPage;
  private sealed?: SealedResultLibraryPage;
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
      void this.openAll();
      return;
    }
    if (!this.snapshot) return;
    const command = matchLibraryIntent(this.snapshot, message);
    if (!command) return;
    switch (command.kind) {
      case 'search':
        void this.work(signal => this.loadPage(signal, undefined, command.query.trim() || undefined));
        break;
      case 'load_more': {
        const token = this.page?.nextToken;
        if (token) void this.work(signal => this.resultState().root ? this.loadSealed(signal, token) : this.loadPage(signal, token, this.page?.query));
        break;
      }
      case 'select_item': {
        const row = this.snapshot.items.find(item => item.id === command.itemId && item.revision === command.expectedRevision);
        if (row) void this.work(signal => this.select(signal, row));
        break;
      }
      // Existing preview has no metadata writer.
      case 'review_field': break;
    }
  }
  selection(): LibraryPortSelection {
    return {
      ...(this.resultState().root ? { sealedResults: true as const } : this.page?.restoreToken ? { restoreToken: this.page.restoreToken } : {}),
      ...(this.snapshot?.selectedItemId ? { itemId: this.snapshot.selectedItemId } : {}),
    };
  }
  /** Private native readiness changed after metadata was loaded. Re-read only
   * the currently held row on the already issued page; do not synthesize a
   * continuation cursor or open an attachment. */
  reselectCurrent():Promise<void>{
    if(this.closed||!this.listener||this.status()!=='ready'||!this.page||!this.snapshot?.selectedItemId)return Promise.resolve();
    const row=this.page.items.find(item=>item.id===this.snapshot?.selectedItemId);
    return row?this.work(signal=>this.select(signal,row)):Promise.resolve();
  }
  capabilities(): BrowserCapabilities | undefined { return this.caps; }
  suspend(): void {
    if (this.closed) return;
    this.active?.abort();
    this.active = undefined;
    this.caps = undefined;
    this.retire();
    this.errorState.set(null);
    this.state.set('idle');
  }
  openAll(restore?: { token?: string; itemId?: string }): Promise<void> {
    if (this.closed || !this.listener) return Promise.resolve();
    return this.work(async signal => {
      if (!this.caps) {
        const caps = await this.backend.capabilities(signal);
        if (!this.current(signal)) return;
        this.caps = caps;
      }
      await this.loadPage(signal, undefined, undefined, restore);
    });
  }
  openSealedResults(itemId?: string): Promise<void> {
    if (this.closed || !this.listener) return Promise.resolve();
    return this.work(async signal => {
      if (!this.caps) {
        const caps = await this.backend.capabilities(signal);
        if (!this.current(signal)) return;
        this.caps = caps;
      }
      if (!this.caps.sealedResearchResultList) throw Error('Sealed results unavailable');
      await this.loadSealed(signal, undefined, itemId);
    });
  }
  private work(action: (signal: AbortSignal) => Promise<void>): Promise<void> {
    this.active?.abort();
    const request = this.active = new AbortController();
    this.errorState.set(null);
    this.state.set('loading');
    return action(request.signal).then(() => {
      if (this.current(request.signal)) this.state.set('ready');
    }, error => {
      if (this.current(request.signal)) {
        this.errorState.set(previewErrorCategory(error));
        this.state.set('error');
      }
    });
  }
  private current(signal: AbortSignal): boolean {
    return !this.closed && this.active?.signal === signal && !signal.aborted;
  }
  private retire(): void {
    this.snapshot = undefined;
    this.page = undefined;
    this.sealed = undefined;
    this.publish({ version: 1, type: 'library.clear' });
  }
  private async loadPage(signal: AbortSignal, token?: string, query?: string, restore?: {token?: string;itemId?: string}): Promise<void> {
    // Retire previous page authority synchronously before the real owner
    // advances its cursor. Loading is reported separately, never fake zero.
    this.retire();
    this.resultState.set({ root: false });
    let page: LibraryPage | undefined;
    let reset = false;
    if (restore?.token) {
      if (this.caps?.libraryPageRestore) {
        try { page = await this.backend.restoreLibrary(restore.token, signal); }
        catch { if (!this.current(signal)) return; reset = true; }
      } else reset = true;
    }
    if (!this.current(signal)) return;
    if (!page) page = await this.backend.library(signal, token, query);
    if (!this.current(signal)) return;
    this.page = page;
    const item = restore?.itemId ? page.items.find(row => row.id === restore.itemId) : restore?.token ? undefined : page.items[0];
    if (item) await this.select(signal, item);
    else this.project();
    if (this.current(signal) && (reset || restore?.itemId && !item)) this.errorState.set('library-reload-reset');
  }
  private async loadSealed(signal: AbortSignal, token?: string, itemId?: string): Promise<void> {
    this.retire();
    this.resultState.set({ root: true });
    const page = await this.backend.sealedResults(token, signal);
    if (!this.current(signal)) return;
    this.sealed = page;
    this.page = page;
    this.resultState.set({ root: true, unverified: page.unverified });
    const item = itemId ? page.items.find(row => row.id === itemId) : page.items[0];
    if (item) await this.select(signal, item);
    else this.project();
    if (this.current(signal) && itemId && !item) this.errorState.set('library-reload-reset');
  }
  private async select(signal: AbortSignal, row: LibraryItemSummary): Promise<void> {
    const response = await this.backend.selectItem(row, signal, this.resultState().root);
    if (!this.current(signal)) return;
    if (response.type !== 'library.snapshot' || !response.snapshot.detail) throw Error('Missing owner detail');
    this.project(response.snapshot.detail, response.snapshot.locale);
  }
  private project(detail?: LibrarySnapshot['detail'], locale: LibrarySnapshot['locale'] = 'zh-CN'): void {
    if (!this.page || !this.caps) throw Error('No active owner page');
    const results = this.resultState().root;
    const snapshot: LibrarySnapshot = {
      viewRevision: ++this.revision, locale, mode: 'list_detail',
      items: this.page.items, selectedItemId: detail?.summary.id, detail,
      canSelect: true, canSearch: !results && this.caps.libraryMetadataSearch === true,
      ...(!results && this.page.query !== undefined ? { query: this.page.query } : {}),
      hasMore: this.page.nextToken !== undefined, canReviewMetadata: false, ...(results ? {resultListing: true as const} : {pageListing: true as const}),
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
    this.sealed = undefined;
    this.listener = undefined;
  }
}
