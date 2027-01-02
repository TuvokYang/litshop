import {InjectionToken} from '@angular/core';
import {decodeIndependentFixtureControl,decodeIndependentFixtureView,type IndependentFixtureView,type IndependentFixtureControl} from '../../../../src/independent-agent-contract.js';

export interface IndependentFixtureReceipt{accepted:true;historyPersisted:boolean;admittedTurn?:string}
export interface IndependentFixturePort{
 status():Promise<IndependentFixtureView>;
 control(message:IndependentFixtureControl):Promise<IndependentFixtureReceipt>;
 dispose():void;
}
export const INDEPENDENT_FIXTURE_PORT=new InjectionToken<IndependentFixturePort>('Isolated standalone ACP acceptance fixture (test only)');
export class FixtureHttpError extends Error{constructor(readonly status:number){super('Fixture request unavailable');}}
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
export function decodeFixtureReceipt(raw:unknown,operation:IndependentFixtureControl['operation']):IndependentFixtureReceipt|undefined{
 if(!record(raw)||!Object.keys(raw).every(k=>['accepted','historyPersisted','admittedTurn'].includes(k))||raw.accepted!==true||typeof raw.historyPersisted!=='boolean')return;
 if(operation==='send'){
  if(typeof raw.admittedTurn!=='string'||!/^[1-9][0-9]{0,19}$/.test(raw.admittedTurn)||BigInt(raw.admittedTurn)>18446744073709551615n)return;
  return {accepted:true,historyPersisted:raw.historyPersisted,admittedTurn:raw.admittedTurn};
 }
 if(Object.hasOwn(raw,'admittedTurn'))return;
 return {accepted:true,historyPersisted:raw.historyPersisted};
}
const MAX_JSON=12*1024*1024;
async function readJson(response:Response,signal:AbortSignal):Promise<unknown>{
 if(!response.ok)throw new FixtureHttpError(response.status);
 if(!response.body||response.headers.get('Content-Type')?.split(';')[0]?.trim().toLowerCase()!=='application/json')throw new FixtureHttpError(503);
 const reader=response.body.getReader(),chunks:Uint8Array[]=[];let count=0;
 try{for(;;){const {done,value}=await reader.read();if(done)break;if(value){count+=value.byteLength;if(count>MAX_JSON){await reader.cancel();throw new FixtureHttpError(503);}chunks.push(value);}}}finally{reader.releaseLock();}
 if(signal.aborted)throw new FixtureHttpError(503);
 const bytes=new Uint8Array(count);let offset=0;for(const chunk of chunks){bytes.set(chunk,offset);offset+=chunk.byteLength;}
 try{return JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes));}catch{throw new FixtureHttpError(503);}
}
/** Called synchronously only in the isolated fixture entry. Accept its real
 * 256-bit fragment bearer, remove it before mounting, and never expose it
 * through DI, URL parameters, history, logs or the ordinary preview port. */
export function acquireIndependentFixturePort(win:Window):IndependentFixturePort|undefined{
 try{
  if(win.top!==win||!/^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}$/.test(win.location.origin)||!['/','/independent-agent.html'].includes(win.location.pathname))return;
  const raw=win.location.hash.slice(1);
  win.history.replaceState(null,'',win.location.pathname);
  if(!/^[a-f0-9]{64}$/.test(raw))return;
  let token=raw,disposed=false,active=false,held:IndependentFixtureView|undefined;
  const lifetime=new AbortController();
  const dispose=()=>{if(disposed)return;disposed=true;token='';held=undefined;lifetime.abort();win.removeEventListener('pagehide',dispose);};
  async function request(control?:IndependentFixtureControl):Promise<unknown>{
   if(disposed||active||!token)throw new FixtureHttpError(403);
   active=true;const signal=AbortSignal.any([lifetime.signal,AbortSignal.timeout(20_000)]);
   try{
    const response=await win.fetch('/api/independent-agent/'+(control?'control':'status'),{
     method:control?'POST':'GET',headers:{Authorization:'Bearer '+token,'X-Litshop-Independent-Fixture':'1',Accept:'application/json',...(control?{'Content-Type':'application/json'}:{})},
     ...(control?{body:JSON.stringify(control)}:{}),credentials:'omit',redirect:'error',cache:'no-store',signal,
    });
    return await readJson(response,signal);
   }finally{active=false;}
  }
  win.addEventListener('pagehide',dispose,{once:true});
  return {
   async status(){
    if(disposed)throw new FixtureHttpError(403);if(active)throw new FixtureHttpError(409);
    held=undefined;const value=decodeIndependentFixtureView(await request());if(!value||disposed)throw new FixtureHttpError(503);
    held=structuredClone(value);return value;
   },
   async control(command){
    const safe=decodeIndependentFixtureControl(command);if(!safe)throw new FixtureHttpError(400);
    if(disposed)throw new FixtureHttpError(403);if(active)throw new FixtureHttpError(409);
    const current=held;
    if(!current||current.viewId!==safe.viewId||!(safe.operation==='start'?current.canStart:safe.operation==='send'?current.canSend:safe.operation==='stop'?current.canStop:current.canClose))throw new FixtureHttpError(409);
    held=undefined; // one exact fixture view, consumed before POST
    const receipt=decodeFixtureReceipt(await request(safe),safe.operation);if(!receipt)throw new FixtureHttpError(503);return receipt;
   },
   dispose,
  };
 }catch{return;}
}
