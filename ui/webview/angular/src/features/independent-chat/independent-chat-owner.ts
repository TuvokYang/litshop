import { DOCUMENT } from '@angular/common';
import { InjectionToken, inject } from '@angular/core';
import { acquireExistingVsCodePort } from '../../shared/owner-mount/vscode-owner-port';
import type { NativeIndependentIntent } from '../../../../src/native-independent-contract.js';

/** Native owner-scoped port. No browser RPC probing or permission inference. */
export interface IndependentChatOwnerPort {
  send(message: NativeIndependentIntent): void;
  subscribe(listener: (message: unknown) => void): () => void;
}
export const INDEPENDENT_CHAT_OWNER = new InjectionToken<IndependentChatOwnerPort>('Native independent conversation owner');
export const INDEPENDENT_CHAT_GLYPH = new InjectionToken<(name: string) => string>('Independent owner asset resolver');

/** Use only in the dedicated native conversation entry injector. Do not use
 * beside another acquireVsCodeApi() consumer within the same document. */
export function acquireVsCodeIndependentChatOwner(): IndependentChatOwnerPort | null {
  const view = inject(DOCUMENT).defaultView;
  return view ? acquireExistingVsCodePort<NativeIndependentIntent>(view) : null;
}
