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
    } finally {
      fixture.destroy();
    }
  }, 30000);
});
