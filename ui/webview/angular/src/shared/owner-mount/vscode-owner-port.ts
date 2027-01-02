/** Only dedicated packaged WebView entrypoints call this. A standalone
 * page with no existing VS Code owner never falls back to an RPC endpoint. */
export interface OwnerMessagePort<Intent> {
  send(intent: Intent): void;
  subscribe(listener: (raw: unknown) => void): () => void;
}
export function acquireExistingVsCodePort<Intent>(view: Window): OwnerMessagePort<Intent> | null {
  const acquire = (view as unknown as {
    acquireVsCodeApi?: () => { postMessage(message: Intent): void };
  }).acquireVsCodeApi;
  if (typeof acquire !== 'function') return null;
  const bridge = acquire.call(view);
  return {
    send: intent => bridge.postMessage(intent),
    subscribe: listener => {
      const receive = (event: MessageEvent<unknown>) => listener(event.data);
      view.addEventListener('message', receive);
      return () => view.removeEventListener('message', receive);
    },
  };
}

export async function mountExistingOwner<Intent>(
  mount: (element: HTMLElement, port: OwnerMessagePort<Intent>) => Promise<{destroy(): void}>,
  view: Window = window,
): Promise<boolean> {
  const element = view.document.getElementById('workspace');
  if (!element) return false;
  const port = acquireExistingVsCodePort<Intent>(view);
  if (!port) return false;
  // Only show the host's own app theme, not a new custom skin.
  const theme = () => {
    view.document.documentElement.dataset['theme'] =
      view.document.body.classList.contains('vscode-dark') ||
      view.document.body.classList.contains('vscode-high-contrast') ? 'dark' : 'light';
  };
  theme();
  const Observer = view.document.defaultView?.MutationObserver;
  const observer = Observer ? new Observer(theme) : undefined;
  observer?.observe(view.document.body, { attributes: true, attributeFilter: ['class'] });
  try {
    const mounted = await mount(element, port);
    view.addEventListener('pagehide', () => {
      observer?.disconnect();
      mounted.destroy();
    }, { once: true });
    return true;
  } catch (error) {
    observer?.disconnect();
    throw error;
  }
}
