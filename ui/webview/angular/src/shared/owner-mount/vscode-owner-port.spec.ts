import { describe, expect, it } from 'vitest';
import { mountExistingOwner, type OwnerMessagePort } from './vscode-owner-port';

describe('Existing VS Code owner port', () => {
  it('does not mount or probe an endpoint when the dedicated owner is missing', async () => {
    const element = document.createElement('main'); element.id = 'workspace'; document.body.append(element);
    try {
      let count = 0;
      expect(await mountExistingOwner(async () => { count++; return {destroy:()=>{}}; })).toBe(false);
      expect(count).toBe(0);
    } finally { element.remove(); }
  });
  it('binds one real owner API, typed messages and exact mount disposal', async () => {
    const element = document.createElement('main'); element.id = 'workspace'; document.body.append(element);
    const sent: unknown[] = [];
    let acquisitions = 0, destroyed = 0, received: unknown;
    const view = window as unknown as { acquireVsCodeApi?: () => { postMessage(value:unknown):void } };
    Object.defineProperty(view, 'acquireVsCodeApi', { configurable:true, value: () => {
      acquisitions++; return { postMessage: (value: unknown) => sent.push(value) };
    } });
    try {
      expect(await mountExistingOwner(async (target, port: OwnerMessagePort<{kind:'ready'}>) => {
        expect(target).toBe(element);
        const unsubscribe=port.subscribe(value=>{ received=value; });
        port.send({kind:'ready'});
        return {destroy:()=>{destroyed++;unsubscribe();}};
      })).toBe(true);
      expect(acquisitions).toBe(1);
      expect(sent).toEqual([{kind:'ready'}]);
      window.dispatchEvent(new MessageEvent('message',{data:{kind:'snapshot'}}));
      expect(received).toEqual({kind:'snapshot'});
      window.dispatchEvent(new Event('pagehide'));
      window.dispatchEvent(new MessageEvent('message',{data:{kind:'stale'}}));
      window.dispatchEvent(new Event('pagehide'));
      expect(destroyed).toBe(1);
      expect(received).toEqual({kind:'snapshot'});
    } finally {
      delete view.acquireVsCodeApi;
      element.remove();
    }
  });
});
