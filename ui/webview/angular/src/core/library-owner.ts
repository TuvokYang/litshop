import { DOCUMENT } from '@angular/common';
import { DestroyRef, Injectable, InjectionToken, computed, inject, signal, type Signal } from '@angular/core';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibrarySnapshot } from '../../../src/library-contracts.js';

// Transport is supplied by an embedding owner. Nothing here discovers an RPC
// endpoint, widens permissions, or decides whether a command is authorized.
export interface LibraryOwnerPort {
  readonly status?: Signal<'idle' | 'loading' | 'ready' | 'error'>;
  send(message: LibraryIntent | { version: 1; type: 'library.ready' }): void;
  subscribe(listener: (message: unknown) => void): () => void;
}
export const LIBRARY_OWNER = new InjectionToken<LibraryOwnerPort>('Litshop library owner port');

/** The VS Code owner bridge is acquired exactly once by the application injector. */
export function acquireVsCodeLibraryOwner(): LibraryOwnerPort | null {
  const view = inject(DOCUMENT).defaultView;
  if (!view) return null;
  const acquire = (view as unknown as {
    acquireVsCodeApi?: () => { postMessage(message: LibraryIntent | { version: 1; type: 'library.ready' }): void };
  }).acquireVsCodeApi;
  if (typeof acquire !== 'function') return null;
  const bridge = acquire();
  return {
    send: message => bridge.postMessage(message),
    subscribe: listener => {
      const receive = (event: MessageEvent<unknown>) => listener(event.data);
      view.addEventListener('message', receive);
      return () => view.removeEventListener('message', receive);
    },
  };
}

/** Session-local authoritative projection, exposed as a read-only signal.
 * Never fabricate a local selection, grant, revision or backend command. */
@Injectable()
export class LibraryOwner {
  private readonly port = inject(LIBRARY_OWNER, { optional: true });
  private readonly destroy = inject(DestroyRef);
  private readonly current = signal<LibraryHostMessage | null>(null);
  private readonly epoch = signal(0);
  private snapshot: LibrarySnapshot | undefined;
  private started = false;
  readonly message = this.current.asReadonly();
  // Stable identity per owner scope, even if clear + next snapshot arrive
  // before Angular renders. A prior scope must not retain form drafts.
  readonly scopes = computed(() => [{ epoch: this.epoch(), message: this.current() }]);
  readonly connected = signal(!!this.port).asReadonly();
  readonly status = computed(() => this.port?.status?.() ?? (this.current() ? 'ready' : 'loading'));
  constructor() {
    this.destroy.onDestroy(() => { this.snapshot = undefined; this.current.set(null); });
  }
  start(): void {
    if (!this.port || this.started) return;
    this.started = true;
    const unsubscribe = this.port.subscribe(raw => this.receive(raw));
    this.destroy.onDestroy(unsubscribe);
    this.port.send({ version: 1, type: 'library.ready' });
  }
  receive(raw: unknown): boolean {
    const decoded = decodeLibraryHostMessage(raw);
    if (!decoded) return false;
    if (decoded.type === 'library.snapshot') {
      if (this.snapshot && decoded.snapshot.viewRevision <= this.snapshot.viewRevision) return false;
      this.snapshot = decoded.snapshot;
    } else {
      this.snapshot = undefined;
      this.epoch.update(value => value + 1);
    }
    this.current.set(decoded);
    return true;
  }
  dispatch(intent: LibraryIntent, shownEpoch: number): boolean {
    if (shownEpoch !== this.epoch() || !this.port || !this.snapshot || !matchLibraryIntent(this.snapshot, intent)) return false;
    // Do not auto-retry an unknown delivery outcome. Owner revalidates this intent.
    try { this.port.send(intent); return true; } catch { return false; }
  }
}
