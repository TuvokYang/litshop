// Canonical renderer's strictly closed native attachment-open lane. A
// validated detail projection and ready edge are presentation witnesses only;
// the physical host independently consumes its retained exact read receipt.
import type {LibraryCommand,NativeLibraryReader} from './library-contracts.js';
type OpenCommand=Extract<LibraryCommand,{kind:'open_native_document'}>;
interface ReaderPort {
 postMessage(message:unknown):void;
 addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
 removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
const PRIVATE_ENTRY='https://litshop.localhost/browser.html';
const record=(value:unknown):value is Record<string,unknown>=>value!==null&&typeof value==='object'&&!Array.isArray(value);
const exact=(value:Record<string,unknown>,keys:string[])=>Object.keys(value).length===keys.length&&keys.every(k=>Object.hasOwn(value,k));
type Edge='ready'|'clear';
export class NativeReaderTransport {
 private serial=0;
 private enabled=false;
 private request=0;
 private presented?:{epoch:number;reader:NativeLibraryReader};
 private pending?:number;
 private disposed=false;
 private readonly receiveMessage=(event:{data:unknown})=>this.receive(event.data);
 constructor(private readonly port:ReaderPort,private readonly changed:(edge:Edge)=>void){
  port.addEventListener('message',this.receiveMessage);
 }
 epoch():number|undefined{return !this.disposed&&this.enabled?this.serial:undefined}
 invalidateSelection(){
  this.presented=undefined;this.pending=undefined;
 }
 private receive(raw:unknown){
  if(this.disposed||!record(raw)||raw.version!==1)return;
  if((raw.type==='workbench.reader.ready'||raw.type==='workbench.reader.clear')&&exact(raw,['version','type'])){
   // A resume can forfeit an earlier clear/result. Every actual ready
   // edge starts a new presentation epoch even if local ready was true.
   this.invalidateSelection();
   if(this.serial===Number.MAX_SAFE_INTEGER){this.enabled=false;this.changed('clear');return;}
   this.serial++;
   this.enabled=raw.type==='workbench.reader.ready';
   this.changed(this.enabled?'ready':'clear');return;
  }
  if(raw.type==='workbench.reader.result'&&exact(raw,['version','type','requestId','outcome'])&&
   (raw.outcome==='admitted'||raw.outcome==='rejected'||raw.outcome==='unavailable')&&this.pending!==undefined&&raw.requestId===this.pending){
   // Admission is not "opened". Conceal may suppress this receipt, so
   // neither result nor absence of result re-enables a consumed choice.
   this.pending=undefined;
  }
 }
 /** Called only with the existing validated detail projection from the
  * same current select read. A ready change invalidates in-flight reads. */
 present(epoch:number|undefined,reader:NativeLibraryReader|undefined):NativeLibraryReader|undefined{
  if(epoch===undefined||epoch!==this.epoch())return undefined;
  this.presented=reader?{epoch,reader}:undefined;
  return reader;
 }
 /** The DOM separately requires a trusted actual user activation. The
  * presented row/choice is consumed locally, including uncertain posting. */
 dispatch(command:OpenCommand,beforePost:()=>void):boolean{
  const current=this.presented;
  if(!current||current.epoch!==this.epoch()||this.pending!==undefined||this.request===Number.MAX_SAFE_INTEGER)return false;
  const reader=current.reader;
  if(command.kind!=='open_native_document'||command.itemId!==reader.itemId||command.expectedRevision!==reader.itemRevision
   ||command.readerOwner!==reader.owner||command.readerViewRevision!==reader.viewRevision
   ||!reader.choices.some(choice=>choice.handle===command.target))return false;
  const requestId=++this.request;this.presented=undefined;this.pending=requestId;
  beforePost();
  // Construct the closed flat envelope explicitly. No path, attachment
  // ID, arbitrary data or generic host method crosses this boundary.
  try{this.port.postMessage({version:1,type:'workbench.reader.intent',requestId,kind:'open_native_document',
   itemId:reader.itemId,expectedRevision:reader.itemRevision,readerOwner:reader.owner,
   readerViewRevision:reader.viewRevision,target:command.target});}
  catch{/* Transport result uncertain. No retry or synthetic opened state. */}
  return true;
 }
 dispose(){
  if(this.disposed)return;
  this.disposed=true;this.enabled=false;this.invalidateSelection();
  try{this.port.removeEventListener('message',this.receiveMessage)}catch{/* host independently retires */}
 }
}
export function connectNativeReader(win:Window,doc:Document,changed:(edge:Edge)=>void):NativeReaderTransport|undefined{
 try{
  if(doc.URL!==PRIVATE_ENTRY||win.top!==win)return;
  const webview=(win as unknown as {chrome?:{webview?:ReaderPort}}).chrome?.webview;
  if(!webview||typeof webview.postMessage!=='function'||typeof webview.addEventListener!=='function'||typeof webview.removeEventListener!=='function')return;
  return new NativeReaderTransport(webview,changed);
 }catch{return undefined;}
}
