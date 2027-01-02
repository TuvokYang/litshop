import { mountOwnedComponent } from '../../shared/owner-mount/mount-owned-component';
import { IndependentChatComponent } from './independent-chat.component';
import {
  INDEPENDENT_CHAT_OWNER,
  INDEPENDENT_CHAT_GLYPH,
  type IndependentChatOwnerPort,
} from './independent-chat-owner';

export interface MountedIndependentChat {
  destroy(): void;
}
export interface MountIndependentChatOptions {
  glyph?: (name: string) => string;
}

/** Mount one native independent owner, not a browser RPC adapter. */
export async function mountIndependentChat(
  element: HTMLElement, owner: IndependentChatOwnerPort, options: MountIndependentChatOptions = {},
): Promise<MountedIndependentChat> {
  const mounted = await mountOwnedComponent(element, 'lit-independent-chat', IndependentChatComponent, [
    { provide: INDEPENDENT_CHAT_OWNER, useValue: owner },
    ...(options.glyph ? [{ provide: INDEPENDENT_CHAT_GLYPH, useValue: options.glyph }] : []),
  ]);
  return { destroy: mounted.destroy };
}
