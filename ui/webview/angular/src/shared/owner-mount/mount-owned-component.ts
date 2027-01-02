import { provideZonelessChangeDetection, type ApplicationConfig, type ComponentRef, type Type } from '@angular/core';
import { createApplication } from '@angular/platform-browser';

export interface OwnedAngularMount<T> {
  readonly ref: ComponentRef<T>;
  readonly alive: () => boolean;
  onDestroy(callback: () => void): void;
  destroy(): void;
}

/** Every embedded panel owns one child node and one Angular application.
 * Reuse actual Angular's DI and teardown, never a global DOM renderer or
 * transport singleton. Existing owner element and sibling content remain. */
export async function mountOwnedComponent<T>(
  element: HTMLElement,
  selector: string,
  component: Type<T>,
  providers: ApplicationConfig['providers'] = [],
): Promise<OwnedAngularMount<T>> {
  const app = await createApplication({ providers: [provideZonelessChangeDetection(), ...providers] });
  const host = element.ownerDocument.createElement(selector);
  try {
    element.append(host);
    const ref = app.bootstrap(component, host);
    let disposed = false;
    const cleanups: Array<() => void> = [];
    return {
      ref,
      alive: () => !disposed,
      onDestroy: callback => {
        if (disposed) callback();
        else cleanups.push(callback);
      },
      destroy: () => {
        if (disposed) return;
        disposed = true;
        try {
          for (const callback of cleanups.splice(0)) {
            try { callback(); } catch { /* preserve native application teardown */ }
          }
        } finally {
          try { app.destroy(); } finally { host.remove(); }
        }
      },
    };
  } catch (error) {
    try { app.destroy(); } finally { host.remove(); }
    throw error;
  }
}
