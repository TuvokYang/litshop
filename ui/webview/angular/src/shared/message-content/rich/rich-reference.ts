import type { RichFenceInput } from './rich-projection';

/** Identity is one bounded batch per message. The parser is not invoked
 * until a rich standalone component actually becomes visible. */
export interface RichBatch { readonly inputs: readonly RichFenceInput[] }
export interface RichReference { readonly batch: RichBatch; readonly index: number }
export function richReferences(inputs:readonly RichFenceInput[]):readonly RichReference[]{
  const batch:RichBatch=Object.freeze({inputs:Object.freeze(inputs.map(input=>Object.freeze({...input})))});
  return Object.freeze(inputs.map((_,index)=>Object.freeze({batch,index})));
}
