import {provideZonelessChangeDetection} from '@angular/core';
import {createApplication} from '@angular/platform-browser';
import type {QuickAssistantHost} from '../../../../src/quick-assistant-contract.js';
import {QuickAssistant} from './quick-assistant.js';
import {QUICK_ASSISTANT_HOST, QUICK_ASSISTANT_GLYPH, type QuickAssistantLocale} from './quick-assistant-store.js';

export interface MountedQuickAssistant {
  applyHostSnapshot(raw: unknown): boolean;
  destroy(): void;
}
export interface MountQuickAssistantOptions {
  locale?: QuickAssistantLocale;
  /** Resolve shipped icon names against the owner's own asset bundle. */
  glyph?: (name: string) => string;
}

/** Embed in a dedicated, already-owned element. No globals, transport discovery,
 * document-wide event listeners, browser routes or fallback dispatch. */
export async function mountQuickAssistant(
  element: HTMLElement, host: QuickAssistantHost, options: MountQuickAssistantOptions = {},
): Promise<MountedQuickAssistant> {
  const app = await createApplication({providers: [
    provideZonelessChangeDetection(),
    {provide: QUICK_ASSISTANT_HOST, useValue: host},
    ...(options.glyph ? [{provide: QUICK_ASSISTANT_GLYPH, useValue: options.glyph}] : []),
  ]});
  // Angular destroys the application and view listeners, but a bootstrap
  // target supplied by an embedding host can remain in the DOM. Own exactly
  // one child, leaving the embedding element and all its siblings intact.
  const mount = element.ownerDocument.createElement('lit-quick-assistant');
  try {
    element.append(mount);
    const ref = app.bootstrap(QuickAssistant, mount);
    if (options.locale) ref.setInput('locale', options.locale);
    let disposed = false;
    return {
      applyHostSnapshot: raw => !disposed && ref.instance.applyHostSnapshot(raw),
      destroy: () => {
        if (disposed) return;
        disposed = true;
        try {
          app.destroy(); // per-instance store.ngOnDestroy retires its controller.
        } finally {
          mount.remove();
        }
      },
    };
  } catch (error) {
    try { app.destroy(); } finally { mount.remove(); }
    throw error;
  }
}
