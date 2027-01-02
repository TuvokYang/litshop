import { projectMessageBlocks, type MessageBlock } from '../../shared/message-content/message-blocks';

export interface ContentView {
  readonly blocks: readonly MessageBlock[];
  readonly text: string;
}
/** Reuse the research and independent conversation's same bounded, inert
 * Markdown AST. The common Angular template interpolates text; no HTML
 * injection, SVG execution or image/link fetching. */
export function projectIndependentContent(text: string): ContentView {
  return { blocks: projectMessageBlocks(text, true), text };
}
