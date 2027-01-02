import { TestBed } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import { App } from '../app/app';
import { LIBRARY_OWNER } from './library-owner';
import { BROWSER_READ_HOST, ReadOnlyLibraryPort } from './read-only-library-port';
import { BrowserReadHost } from '../../../src/browser-host.js';

const environment = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;
const origin = environment?.['LITSHOP_ANGULAR_PREVIEW_URL'];
const localOrigin = origin && /^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}$/.test(origin) ? origin : undefined;

// Opt-in actual HTTP + controlled daemon fixture. It uses Angular TestBed's
// DOM environment (not Playwright or native PDF rendering), and does not start
// providers or create a fallback fixture when the endpoint is missing.
describe.skipIf(!localOrigin)('Angular library through actual read-only daemon preview', () => {
  it('renders real rows, opens exact owner details and retains a selected row through re-selection', async () => {
    const request: typeof fetch = (url, init) => {
      const relative = typeof url === 'string' ? url : url instanceof URL ? url.pathname : url.url;
      if (!relative.startsWith('/api/preview/')) throw Error('Unexpected preview route');
      return fetch(localOrigin + relative, { ...init,
        headers: { ...(init?.headers as Record<string, string> | undefined),
          ...(init?.method === 'POST' ? { Origin: localOrigin! } : {}) },
      });
    };
    TestBed.configureTestingModule({
      imports: [App],
      providers: [
        { provide: LIBRARY_OWNER, useExisting: ReadOnlyLibraryPort },
        { provide: BROWSER_READ_HOST, useValue: new BrowserReadHost(request) },
      ],
    });
    const fixture = TestBed.createComponent(App);
    const root: HTMLElement = fixture.nativeElement;
    const port = TestBed.inject(ReadOnlyLibraryPort);
    const waitReady = async () => {
      for (let i = 0; i < 200; i++) {
        await fixture.whenStable();
        if (port.status() === 'ready') return;
        if (port.status() === 'error') throw Error('Actual daemon read failed');
        await new Promise(resolve => setTimeout(resolve, 50));
      }
      throw Error('Actual daemon read timed out');
    };
    try {
      fixture.detectChanges();
      await waitReady();
      const rows = [...root.querySelectorAll<HTMLButtonElement>('button[role="option"]')];
      expect(rows.length).toBeGreaterThan(1);
      const second = rows[1]!;
      second.click();
      await waitReady();
      expect(second.getAttribute('aria-selected')).toBe('true');
      const expected = root.querySelector('.shared-library-inspector')?.textContent;
      expect(expected).toContain(second.textContent!.trim());
      second.click();
      await waitReady();
      expect(root.querySelectorAll('button[role="option"]')[1]).toBe(second);
      expect(root.querySelector('.shared-library-inspector')?.textContent).toBe(expected);
      expect(root.querySelector('.library-meta-add')).toBeNull();
      const firstId = rows[0]!.getAttribute('data-library-item');
      const more = root.querySelector<HTMLButtonElement>('button.library-more');
      expect(more).not.toBeNull(); // Reviewed fixture must contain a continuation page.
      if (more) {
        more.click();
        await waitReady();
        const nextRow = root.querySelector<HTMLButtonElement>('button[role="option"]')!;
        expect(nextRow.getAttribute('data-library-item')).not.toBe(firstId);
        expect(second.isConnected).toBe(false);
        // Search only if the actual owner declares the capability.
        // The Angular shell uses the exact same service to leave and restore
        // a real page, rather than a second cursor/path implementation.
        const selected = port.selection();
        expect(selected.restoreToken).toBeDefined();
        port.suspend();
        await fixture.whenStable();
        expect(root.querySelectorAll('button[role="option"]')).toHaveLength(0);
        // A local refresh does not clear the actual owner's opaque anchor.
        await port.openAll({token:selected.restoreToken,itemId:selected.itemId});
        await waitReady();
        expect(root.querySelector<HTMLButtonElement>('button[role="option"]')!.getAttribute('data-library-item')).toBe(nextRow.getAttribute('data-library-item'));
        const search = root.querySelector<HTMLInputElement>('input[type="search"]');
        expect(search).not.toBeNull(); // Existing actual metadata-search capability.
        if (search) {
          const title = nextRow.title;
          search.value = title;
          search.dispatchEvent(new Event('input', { bubbles: true }));
          search.closest('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
          await waitReady();
          const titles = [...root.querySelectorAll<HTMLButtonElement>('button[role="option"]')].map(row => row.title);
          expect(titles).toContain(title);
        }
        const withdrawn=port.selection();
        port.suspend();
        await TestBed.inject(BROWSER_READ_HOST).clear('library');
        await port.openAll({token:withdrawn.restoreToken,itemId:withdrawn.itemId});
        await waitReady();
        // Cross-mode owner clear intentionally invalidates the token; the
        // port must report the reset, not bypass or reconstruct old authority.
        expect(port.error()).toBe('library-reload-reset');
        expect(root.querySelector<HTMLButtonElement>('button[role="option"]')!.getAttribute('data-library-item')).toBe(firstId);
      }
    } finally {
      fixture.destroy();
    }
  }, 30000);
});
