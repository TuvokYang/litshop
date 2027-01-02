import { DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import { BrowserReadHost, previewErrorCategory, type BrowserCapabilities, type LibraryPage, type SealedResultLibraryPage } from '../../../src/browser-host.js';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibrarySnapshot, type LibraryItemSummary } from '../../../src/library-contracts.js';
import {matchesNativeCollection,type NativeCollectionTree,type NativeCollectionSelection,type NativeCollectionTreePort} from '../features/native-reader-owner/native-collection-tree';
import {NativeReaderStore} from '../features/native-reader/native-reader-store';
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
  private readonly reader=inject(NativeReaderStore,{optional:true});
  private readonly destroy = inject(DestroyRef);
  private readonly state = signal<'idle' | 'loading' | 'ready' | 'error'>('idle');
  readonly status = this.state.asReadonly();
  private readonly errorState = signal<ReturnType<typeof previewErrorCategory> | 'library-reload-reset' | null>(null);
  readonly error = this.errorState.asReadonly();
  private readonly resultState = signal<{ root: boolean; unverified?: number }>({ root: false });
  readonly result = this.resultState.asReadonly();
  private readonly treeState=signal<NativeCollectionTree|null>(null);
  readonly collectionTree=this.treeState.asReadonly();
  private readonly collectionState=signal<NativeCollectionSelection|null>(null);
  readonly selectedCollection=this.collectionState.asReadonly();
  private treePort():NativeCollectionTreePort|undefined{
    const port=this.backend as BrowserReadHost&Partial<NativeCollectionTreePort>;
    return this.backend.hostMode==='native-read'&&this.caps?.libraryTree===true&&
      typeof port.readLibraryTree==='function'&&typeof port.readLibraryCollection==='function'?port as NativeCollectionTreePort:undefined;
  }
  private listener?: (message: unknown) => void;
  private page?: LibraryPage;
  private depth = 0;
  private readonly previousRevisionState = signal<number|null>(null);
  readonly previousRevision = this.previousRevisionState.asReadonly();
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
  send(message: LibraryIntent | { version: 1; type: 'library.ready' },activation?:Event): void {
    if (this.closed || !this.listener) return;
    if (message.type === 'library.ready') {
      if (this.started) return;
      this.started = true;
      void this.openAll();
      return;
    }
    if (this.state() === 'loading' || !this.snapshot) return;
    const command = matchLibraryIntent(this.snapshot, message);
    if (!command) return;
    switch (command.kind) {
      case 'search':
        void this.work(signal => this.loadPage(signal, undefined, command.query.trim() || undefined));
        break;
      case 'load_more': {
        const token = this.page?.nextToken;
        if (token) {
          const depth = this.depth + 1, query = this.page?.query;
          const collection=this.collectionState();
          void this.work(signal => collection?this.loadCollection(signal,collection,token,depth):this.resultState().root ? this.loadSealed(signal, token, undefined, depth) : this.loadPage(signal, token, query, undefined, depth));
        }
        break;
      }
      case 'select_item': {
        const row = this.snapshot.items.find(item => item.id === command.itemId && item.revision === command.expectedRevision);
        if (row) void this.work(signal => this.select(signal, row,activation));
        break;
      }
      // Existing preview has no metadata writer.
      case 'review_field': break;
    }
  }
  selection(): LibraryPortSelection {
    if(this.collectionState())return {}; // private tree witness is never persisted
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
  /** A native continuation is single-use. Reconstruct a previous ordinal only
   * through the owner's freshly issued pages; never keep or guess old tokens. */
  previous(expectedRevision: number): boolean {
    if (this.closed || !this.listener || this.state() === 'loading' ||
        this.previousRevisionState() !== expectedRevision ||
        this.snapshot?.viewRevision !== expectedRevision ||
        this.caps?.libraryPagination !== true || this.depth < 1 || this.depth > 129) return false;
    const target = this.depth - 1, sealed = this.resultState().root,collection=this.collectionState(),treePort=this.treePort();
    void this.work(async signal => {
      this.retire();
      let page: LibraryPage = collection&&treePort?await treePort.readLibraryCollection(collection,undefined,signal):sealed ? await this.backend.sealedResults(undefined, signal) : await this.backend.library(signal);
      if (!this.current(signal)) return;
      let at=0;
      while (at<target && page.nextToken) {
        page = collection&&treePort?await treePort.readLibraryCollection(collection,page.nextToken,signal):sealed ? await this.backend.sealedResults(page.nextToken, signal) : await this.backend.library(signal, page.nextToken);
        if (!this.current(signal)) return;
        at++;
      }
      this.page = page;
      this.depth = at;
      if (sealed) {
        const result = page as SealedResultLibraryPage;
        this.sealed = result;
        this.resultState.set({root:true,unverified:result.unverified});
      } else this.resultState.set({root:false});
      if (page.items[0]) await this.select(signal, page.items[0]);
      else this.project();
    });
    return true;
  }
  capabilities(): BrowserCapabilities | undefined { return this.caps; }
  suspend(): void {
    if (this.closed) return;
    this.active?.abort();
    this.active = undefined;
    this.caps = undefined;
    this.treeState.set(null);this.collectionState.set(null);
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
  openCollection(selection:NativeCollectionSelection):boolean{
    if(this.closed||!this.listener||this.state()==='loading'||!this.treePort()||!matchesNativeCollection(this.treeState()??undefined,selection))return false;
    void this.work(signal=>this.loadCollection(signal,selection));return true;
  }
  moreCollections(tree:NativeCollectionTree,token:string):boolean{
    const port=this.treePort();
    if(this.closed||!this.listener||this.state()==='loading'||!port||tree!==this.treeState()||tree.nextToken!==token)return false;
    const selected=this.snapshot?.selectedItemId;
    void this.work(async signal=>{
      // The physical read retires the attachment receipt even though the
      // issued literature page remains current. Renew only the held row.
      const next=await port.readLibraryTree(token,signal);
      if(!this.current(signal))return;this.treeState.set(next);
      const row=this.page?.items.find(r=>r.id===selected);
      if(row)await this.select(signal,row);
    });return true;
  }
  refreshCollections():boolean{
    if(this.closed||!this.listener||this.state()==='loading'||!this.treePort())return false;
    // Fresh All establishes the actual native library before tree discovery.
    // Never replay opaque old tree owner/tokens after a stale org revision.
    this.treeState.set(null);
    void this.openAll();return true;
  }
  private async ensureTree(signal:AbortSignal):Promise<void>{
    const port=this.treePort();if(!port||this.treeState())return;
    try{const tree=await port.readLibraryTree(undefined,signal);if(this.current(signal))this.treeState.set(tree);}
    catch(error){if(this.current(signal)){this.treeState.set(null);this.errorState.set(previewErrorCategory(error));}}
  }
  private async loadCollection(signal:AbortSignal,selection:NativeCollectionSelection,token?:string,depth=0):Promise<void>{
    const port=this.treePort();
    if(!port||!matchesNativeCollection(this.treeState()??undefined,selection))throw Error('Collection unavailable');
    this.retire();this.resultState.set({root:false});this.collectionState.set(null);
    const page=await port.readLibraryCollection(selection,token,signal);
    if(!this.current(signal))return;
    this.page=page;this.depth=depth;this.collectionState.set(selection);
    if(page.items[0])await this.select(signal,page.items[0]);else this.project();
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
        if(this.collectionState()||this.caps?.libraryTree){this.treeState.set(null);this.collectionState.set(null);this.retire();}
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
    this.depth = 0;
    this.previousRevisionState.set(null);
    this.page = undefined;
    this.sealed = undefined;
    this.publish({ version: 1, type: 'library.clear' });
  }
  private async loadPage(signal: AbortSignal, token?: string, query?: string, restore?: {token?: string;itemId?: string}, depth = 0): Promise<void> {
    // Retire previous page authority synchronously before the real owner
    // advances its cursor. Loading is reported separately, never fake zero.
    this.retire();
    this.resultState.set({ root: false });this.collectionState.set(null);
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
    this.depth = depth;
    await this.ensureTree(signal);if(!this.current(signal))return;
    const item = restore?.itemId ? page.items.find(row => row.id === restore.itemId) : restore?.token ? undefined : page.items[0];
    if (item) await this.select(signal, item);
    else this.project();
    if (this.current(signal) && (reset || restore?.itemId && !item)) this.errorState.set('library-reload-reset');
  }
  private async loadSealed(signal: AbortSignal, token?: string, itemId?: string, depth = 0): Promise<void> {
    this.retire();
    this.resultState.set({ root: true });this.collectionState.set(null);
    const page = await this.backend.sealedResults(token, signal);
    if (!this.current(signal)) return;
    this.sealed = page;
    this.page = page;
    this.depth = depth;
    this.resultState.set({ root: true, unverified: page.unverified });
    await this.ensureTree(signal);if(!this.current(signal))return;
    const item = itemId ? page.items.find(row => row.id === itemId) : page.items[0];
    if (item) await this.select(signal, item);
    else this.project();
    if (this.current(signal) && itemId && !item) this.errorState.set('library-reload-reset');
  }
  /** A trusted DOM Event remains a local object. It is never forwarded in
   * an HTTP/RPC body, persisted or reused for automatic page selection. */
  private async select(signal: AbortSignal, row: LibraryItemSummary,activation?:Event): Promise<void> {
    const host=this.backend as BrowserReadHost&{selectItemFromUser?: (row:LibraryItemSummary,signal:AbortSignal,requireSealed:boolean,event:Event)=>Promise<LibraryHostMessage>};
    const response = this.caps?.libraryTree===true&&activation?.isTrusted===true&&typeof host.selectItemFromUser==='function'
      ?await host.selectItemFromUser(row,signal,this.resultState().root,activation)
      :await this.backend.selectItem(row, signal, this.resultState().root);
    if (!this.current(signal)) return;
    if (response.type !== 'library.snapshot' || !response.snapshot.detail) throw Error('Missing owner detail');
    this.project(response.snapshot.detail, response.snapshot.locale,response.snapshot);
  }
  private project(detail?: LibrarySnapshot['detail'], locale: LibrarySnapshot['locale'] = 'zh-CN',ownerSnapshot?:LibrarySnapshot): void {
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
    this.reader?.bindInspectorPresentation(ownerSnapshot,snapshot);
    this.previousRevisionState.set(this.caps.libraryPagination === true && this.depth>0 && this.depth<=129 ? snapshot.viewRevision : null);
    this.publish(message);
  }
  private publish(message: LibraryHostMessage): void { this.listener?.(message); }
  private close(): void {
    if (this.closed) return;
    this.closed = true;
    this.active?.abort();
    this.snapshot = undefined;this.treeState.set(null);this.collectionState.set(null);
    this.depth = 0;
    this.previousRevisionState.set(null);
    this.page = undefined;
    this.sealed = undefined;
    this.listener = undefined;
  }
}
