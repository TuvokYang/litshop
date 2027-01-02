import type {LibraryPage} from '../../../../src/browser-host.js';

export interface NativeCollectionNode{readonly id:string;readonly name:string;readonly parentId?:string}
export interface NativeCollectionTree{
 readonly treeOwner:string;readonly organizationRevision:string;readonly total:number;readonly unclassified:number;
 /** Only issued nodes; a missing child on a partial page is not proof of an empty branch. */
 readonly collections:readonly NativeCollectionNode[];readonly hasMore:boolean;readonly nextToken?:string;
}
export interface NativeCollectionSelection{
 readonly treeOwner:string;readonly organizationRevision:string;readonly collection:string;
}
export interface NativeCollectionTreePort{
 readLibraryTree(token:string|undefined,signal:AbortSignal):Promise<NativeCollectionTree>;
 readLibraryCollection(selection:NativeCollectionSelection,token:string|undefined,signal:AbortSignal):Promise<LibraryPage>;
}
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,required:readonly string[],optional:readonly string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
export const nativeCollectionId=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const v4=(v:unknown):v is string=>nativeCollectionId(v)&&v[14]==='4'&&/[89ab]/.test(v[19]!);
const orgRev=(v:unknown):v is string=>typeof v==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(v)&&BigInt(v)<=18446744073709551615n;
const count=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const text=(v:unknown):v is string=>typeof v==='string'&&v.length>0&&new TextEncoder().encode(v).length<=512&&!v.includes('\0')&&!/\p{Cs}/u.test(v);
export function decodeNativeCollectionTree(raw:unknown,prior?:NativeCollectionTree,consumed?:string):NativeCollectionTree|undefined{
 if(!record(raw)||!exact(raw,['treeOwner','organizationRevision','total','unclassified','collections','hasMore'],['nextToken'])||
 !v4(raw.treeOwner)||!orgRev(raw.organizationRevision)||!count(raw.total)||!count(raw.unclassified)||raw.unclassified>raw.total||
 !Array.isArray(raw.collections)||raw.collections.length>128||typeof raw.hasMore!=='boolean'||raw.hasMore!==(raw.nextToken!==undefined)||
 (raw.hasMore&&(raw.collections.length!==128||!nativeCollectionId(raw.nextToken)||raw.nextToken===consumed)))return;
 if(prior&&(prior.nextToken!==consumed||prior.treeOwner!==raw.treeOwner||prior.organizationRevision!==raw.organizationRevision||
   prior.total!==raw.total||prior.unclassified!==raw.unclassified))return;
 const nodes=[...(prior?.collections??[])],ids=new Set(nodes.map(n=>n.id));
 if(nodes.length+raw.collections.length>50_000)return;
 for(const n of raw.collections){
  if(!record(n)||!exact(n,['id','name'],['parentId'])||!nativeCollectionId(n.id)||ids.has(n.id)||!text(n.name)||
   (Object.hasOwn(n,'parentId')&&(!nativeCollectionId(n.parentId)||!ids.has(n.parentId))))return;
  const node:NativeCollectionNode=Object.freeze({id:n.id,name:n.name,...(nativeCollectionId(n.parentId)?{parentId:n.parentId}:{})});
  nodes.push(node);ids.add(node.id);
 }
 return Object.freeze({treeOwner:raw.treeOwner,organizationRevision:raw.organizationRevision,total:raw.total,unclassified:raw.unclassified,
  collections:Object.freeze(nodes),hasMore:raw.hasMore,...(nativeCollectionId(raw.nextToken)?{nextToken:raw.nextToken}:{})});
}
export function nativeCollectionSelection(tree:NativeCollectionTree,collection:string):NativeCollectionSelection|undefined{
 if(collection!=='unclassified'&&!tree.collections.some(n=>n.id===collection))return;
 return Object.freeze({treeOwner:tree.treeOwner,organizationRevision:tree.organizationRevision,collection});
}
export function matchesNativeCollection(tree:NativeCollectionTree|undefined,selection:NativeCollectionSelection):boolean{
 return !!tree&&tree.treeOwner===selection.treeOwner&&tree.organizationRevision===selection.organizationRevision&&
  (selection.collection==='unclassified'||tree.collections.some(n=>n.id===selection.collection));
}
