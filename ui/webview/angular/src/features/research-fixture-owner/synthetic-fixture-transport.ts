import {InjectionToken} from '@angular/core';
import {decodeSyntheticControl,type SyntheticControl} from '../../../../src/synthetic-agent-contract.js';

export class SyntheticHttpError extends Error {
 constructor(readonly status:number){super('Synthetic request unavailable');}
}
export interface SyntheticFixtureTransport {
 readonly available:boolean;
 request(control:SyntheticControl|undefined,signal:AbortSignal):Promise<unknown>;
}
export const SYNTHETIC_FIXTURE_TRANSPORT=new InjectionToken<SyntheticFixtureTransport>('Isolated synthetic ACP fixture transport');

type LocationOwner={location:Pick<Location,'href'|'pathname'|'hash'>;history:Pick<History,'replaceState'>};
/** Called only by the isolated acceptance page. Never expose the token as an
 * input, snapshot, storage value, logger, query parameter or ordinary owner port. */
export function captureSyntheticFixtureTransport(browser:LocationOwner,send:typeof fetch=fetch):SyntheticFixtureTransport{
 const raw=browser.location.hash.slice(1),url=new URL(browser.location.href);
 // Fragment never reached HTTP. Remove it even if it was not admissible.
 browser.history.replaceState(null,'',browser.location.pathname);
 const token=url.protocol==='http:'&&url.hostname==='127.0.0.1'&&!!url.port&&
  (url.pathname==='/'||url.pathname==='/synthetic-agent.html')&&!url.search&&/^[a-f0-9]{64}$/.test(raw)?raw:undefined;
 return {
  available:token!==undefined,
  async request(control,signal){
   if(!token||signal.aborted)throw new SyntheticHttpError(403);
   const exact=control===undefined?undefined:decodeSyntheticControl(control);
   if(control!==undefined&&!exact)throw new SyntheticHttpError(400);
   const r=await send('/api/synthetic-agent/'+(exact?'control':'status'),{
    method:exact?'POST':'GET',
    headers:{Authorization:'Bearer '+token,'X-Litshop-Synthetic':'1',Accept:'application/json',...(exact?{'Content-Type':'application/json'}:{})},
    ...(exact?{body:JSON.stringify(exact)}:{}),credentials:'omit',redirect:'error',cache:'no-store',
    signal:AbortSignal.any([signal,AbortSignal.timeout(20000)]),
   });
   if(!r.ok)throw new SyntheticHttpError(r.status);
   if(!r.body||!r.headers.get('Content-Type')?.startsWith('application/json'))throw new SyntheticHttpError(503);
   const reader=r.body.getReader(),chunks:Uint8Array[]=[];let count=0;
   try{for(;;){const {done,value}=await reader.read();if(done)break;if(value){if((count+=value.length)>512*1024){await reader.cancel();throw new SyntheticHttpError(503);}chunks.push(value);}}}
   finally{reader.releaseLock();}
   const bytes=new Uint8Array(count);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.length;}
   return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes)) as unknown;
  },
 };
}
