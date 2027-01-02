import {mountOwnedComponent} from '../../shared/owner-mount/mount-owned-component';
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
  const mounted = await mountOwnedComponent(element, 'lit-quick-assistant', QuickAssistant, [
    {provide: QUICK_ASSISTANT_HOST, useValue: host},
    ...(options.glyph ? [{provide: QUICK_ASSISTANT_GLYPH, useValue: options.glyph}] : []),
  ]);
  try {
    if (options.locale) mounted.ref.setInput('locale', options.locale);
    return {
      applyHostSnapshot: raw => mounted.alive() && mounted.ref.instance.applyHostSnapshot(raw),
      destroy: mounted.destroy,
    };
  } catch (error) {
    mounted.destroy();
    throw error;
  }
}
