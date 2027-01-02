import {lstat,realpath} from 'node:fs/promises';
import path from 'node:path';

export type Asset={body:Buffer;type:string};
export async function plainPath(p:string,kind:'directory'|'file'){
  if(!path.isAbsolute(p)||p!==path.resolve(p)||p!==await realpath(p))throw Error('Preview path must be canonical and local');
  const s=await lstat(p);if(s.isSymbolicLink()||(kind==='directory'?!s.isDirectory():!s.isFile()))throw Error('Preview path type mismatch');return p;
}
