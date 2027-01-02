import {alias,bindingToken,exact,type Request} from './archived-task-contract';
import type {PrivateArchivedTaskPort} from './archived-task-owner';
export const NATIVE_ARCHIVED_TASK_URL='https://litshop.localhost/archived-task/artifacts.html';
interface NativeMessagePort{
 postMessage(value:unknown):void;
 addEventListener(type:'message',fn:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',fn:(event:{data:unknown})=>void):void;
}
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
type Ready=Readonly<{version:1;type:'sealed-task-artifact.ready';binding:string;resultView:string}>;
function ready(raw:unknown):Ready|undefined{
 if(!record(raw)||!exact(raw,['version','type','binding','resultView'])||raw.version!==1||raw.type!=='sealed-task-artifact.ready'||!bindingToken(raw.binding)||!alias(raw.resultView))return;
 return {version:1,type:raw.type,binding:raw.binding,resultView:raw.resultView};
}
/** Called synchronously by the dedicated compiled private entry before any
 * asynchronous Angular application creation. No query, ordinary browser or
 * other native component origin can install this port. */
export function prepareNativeArchivedTaskPort(win:Window,doc:Document,onReady:(port:PrivateArchivedTaskPort)=>void):(()=>void)|undefined{
 const documentCurrent=()=>doc.URL===NATIVE_ARCHIVED_TASK_URL&&doc.defaultView===win&&win.top===win;
 try{
  if(!documentCurrent())return;
  const web=(win as unknown as {chrome?:{webview?:NativeMessagePort}}).chrome?.webview;
  if(!web||typeof web.postMessage!=='function'||typeof web.addEventListener!=='function'||typeof web.removeEventListener!=='function')return;
  let disposed=false,binding:Ready|undefined,deliver:((raw:unknown)=>void)|undefined,attached=false;
  const current=()=>!disposed&&documentCurrent();
  const dispose=()=>{if(disposed)return;disposed=true;deliver=undefined;web.removeEventListener('message',receive);};
  const receive=(event:{data:unknown})=>{
   if(!current()){dispose();return}
   if(!binding){
    const offer=ready(event.data);if(!offer)return;
    binding=offer;
    const port:PrivateArchivedTaskPort={
     binding:offer.binding,resultView:offer.resultView,current,
     attach(cb){
      if(!current()||attached)throw Error('Archived task owner already attached');
      attached=true;deliver=cb;
      web.postMessage({version:1,type:'sealed-task-artifact.initial',binding:offer.binding,resultView:offer.resultView});
      return dispose;
     },
     issue(request:Request,activation:Event){
      if(!current()||!attached||request.binding!==offer.binding||request.resultView!==offer.resultView||activation.type!=='click'||activation.isTrusted!==true)return false;
      web.postMessage(request);return true;
     },
     retire:dispose,
    };
    try{onReady(port);}catch{dispose();}
    return;
   }
   // Never accept a second ready as a new binding. The scoped service checks
   // exact frame/revision/request and retires on clear or malformed payload.
   deliver?.(event.data);
  };
  web.addEventListener('message',receive);return dispose;
 }catch{return;}
}
