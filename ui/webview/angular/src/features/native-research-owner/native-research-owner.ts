import {InjectionToken} from '@angular/core';
import type {NativeResearchIntent} from '../../../../src/native-research-contract.js';

/** The caller owns exactly one already reviewed immutable actor binding.
 * The native contract intentionally carries no private project/task handle.
 * A different actor must destroy this mount and create another port/mount. */
export interface NativeResearchOwnerPort {
  send(intent:NativeResearchIntent):void|boolean;
  subscribe?(receive:(message:unknown)=>void):()=>void;
}
export const NATIVE_RESEARCH_OWNER=new InjectionToken<NativeResearchOwnerPort>('Litshop native research owner');
export const NATIVE_RESEARCH_GLYPH=new InjectionToken<(name:string)=>string>('Litshop native research glyph source');
