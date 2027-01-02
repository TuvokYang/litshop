import { computed, DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import type { LibraryIntent, LibraryItemSummary, LibrarySnapshot } from '../../../../src/library-contracts.js';
import { decodeNativeReaderEdge, decodeNativeReaderReply, nativeReaderOpen, selectedReaderRow, type NativeReaderOpen, type NativeReaderProjection } from './native-reader-contract';

/** Passed by the already-reviewed native owner mount, never discovered by a
 * generic browser route, query flag, active tab, or ordinary HTTP client. */
export interface NativeReaderOwnerPort {
 postMessage(message:NativeReaderOpen):void;
 subscribe(listener:(message:unknown)=>void):()=>void;
}
export const NATIVE_READER_OWNER_PORT=new InjectionToken<NativeReaderOwnerPort>('Dedicated private native reader owner');
export interface ReaderSelectionTicket {
 readonly serial:number;readonly ownerEpoch:number;readonly row:LibraryItemSummary;readonly requireSealed:boolean;readonly defaultRequested:boolean;
}
type Presented={readonly ticket:ReaderSelectionTicket;readonly reader:NativeReaderProjection};
export type ReaderAdmission='admitted'|'rejected'|'unavailable';
// Native admission expires after 10s. Leave a small transport grace period,
// then retire exactly that one request; no replay or restored choices.
const OPEN_RECEIPT_MS=12_000;
const OPEN_NOTICE_MS=8_000;

@Injectable()
export class NativeReaderStore {
 private readonly port=inject(NATIVE_READER_OWNER_PORT,{optional:true});
 private readonly lifetime=inject(DestroyRef);
 private readonly state=signal<Presented|null>(null);
 private readonly ready=signal(false);
 private readonly ownerEpoch=signal(0);
 private readonly lastAdmission=signal<ReaderAdmission|null>(null);
 private readonly openingState=signal(false);
 private readonly inspectorDisplayRevision=signal<number|null>(null);
 private readonly noticeState=signal<Exclude<ReaderAdmission,'admitted'>|null>(null);
 private receiptTimer?:ReturnType<typeof setTimeout>;
 private noticeTimer?:ReturnType<typeof setTimeout>;
 private serial=0;
 private requests=0;
 private read?:ReaderSelectionTicket;
 private pending?:number;
 private disposed=false;

 readonly connected=this.ready.asReadonly();
 readonly readinessEpoch=this.ownerEpoch.asReadonly();
 readonly admission=this.lastAdmission.asReadonly();
 readonly opening=this.openingState.asReadonly();
 readonly notice=this.noticeState.asReadonly();
 /** Presentation-only. Do not show or persist opaque ticket coordinates,
  * manifest paths, actual attachment IDs or an inferred Open success. */
 readonly view=computed(()=>{
  const p=this.state();
  return p?{serial:p.ticket.serial,itemId:p.reader.itemId,itemRevision:p.reader.itemRevision,choices:p.reader.choices,truncated:p.reader.truncated,defaultAvailable:p.reader.defaultHandle!==undefined,...(p.reader.inspector&&this.inspectorDisplayRevision()!==null?{inspector:p.reader.inspector,inspectorDisplayRevision:this.inspectorDisplayRevision()}:{} )}:null;
 });
 constructor(){
  if(this.port){const close=this.port.subscribe(raw=>this.receive(raw));this.lifetime.onDestroy(close);}
  this.lifetime.onDestroy(()=>{this.disposed=true;this.ready.set(false);this.invalidateBeforeRead();});
 }
 private receive(raw:unknown):void{
  if(this.disposed||!this.port)return;
  const edge=decodeNativeReaderEdge(raw);if(!edge)return;
  if(edge.type==='workbench.reader.result'){
   if(this.pending!==edge.requestId)return;
   this.settle(edge.requestId,edge.outcome);return;
  }
  this.state.set(null);this.inspectorDisplayRevision.set(null);this.clearPending();this.lastAdmission.set(null);this.clearNotice();
  if(this.ownerEpoch()===Number.MAX_SAFE_INTEGER){this.ready.set(false);this.read=undefined;return;}
  this.ownerEpoch.update(n=>n+1);this.ready.set(edge.type==='workbench.reader.ready');
 }
 /** Call synchronously before every actually issued non-capabilities native
  * read (including navigation, pagination and failed selection), as the
  * native physical read route retires the prior reader admission. */
 invalidateBeforeRead():void{
  this.read=undefined;this.state.set(null);this.inspectorDisplayRevision.set(null);this.clearPending();this.lastAdmission.set(null);this.clearNotice();
 }
 /** Bind the real list select intent before the embedding owner starts I/O.
  * Even when reader is unavailable the ordinary metadata selection can
  * proceed with a ticket; no open choices can be presented without ready. */
 beginSelection(snapshot:LibrarySnapshot,intent:LibraryIntent,userActivation?:Pick<Event,'isTrusted'>):ReaderSelectionTicket|undefined{
  if(this.disposed||!this.port||this.pending!==undefined)return;
  this.invalidateBeforeRead();
  const row=selectedReaderRow(snapshot,intent);if(!row||this.serial>=Number.MAX_SAFE_INTEGER)return;
  const ticket=Object.freeze({serial:++this.serial,ownerEpoch:this.ready()?this.ownerEpoch():-1,row:Object.freeze({...row}),requireSealed:snapshot.resultListing===true,defaultRequested:this.ready()&&userActivation?.isTrusted===true});
  this.read=ticket;return ticket;
 }
 /** Bind the exact selected-row receipt to the owner's next local UI
  * projection, whose revision is independently incremented by Angular.
  * Never compare a renderer-local revision to the raw native read revision. */
 bindInspectorPresentation(owner:LibrarySnapshot|undefined,displayed:LibrarySnapshot):void{
  this.inspectorDisplayRevision.set(null);
  const p=this.state(),data=p?.reader.inspector,source=owner?.detail?.summary,visible=displayed.detail?.summary;
  if(!p||!data||!owner||!source||!visible||!Number.isSafeInteger(displayed.viewRevision)||displayed.viewRevision<=0||
   p.ticket.ownerEpoch!==this.ownerEpoch()||owner.viewRevision!==data.viewRevision||
   owner.selectedItemId!==data.itemId||displayed.selectedItemId!==data.itemId||
   source.id!==data.itemId||visible.id!==data.itemId||source.revision!==data.itemRevision||visible.revision!==data.itemRevision)return;
  this.inspectorDisplayRevision.set(displayed.viewRevision);
 }
 /** An aborted/failed native read may retire only its own ticket. A late
  * failure must not hide the newer selected-row choices. */
 retireSelection(ticket:ReaderSelectionTicket):void{
  if(this.read===ticket)this.invalidateBeforeRead();
 }
 /** Accept only the actual reply for the still-held physical read request.
  * Return existing metadata format so no ordinary LibraryView validator or
  * renderer ever needs to trust the private native extension. */
 completeSelection(ticket:ReaderSelectionTicket,raw:unknown){
  if(this.disposed||ticket!==this.read)return;
  this.read=undefined;
  const decoded=decodeNativeReaderReply(raw,ticket.row,ticket.requireSealed);
  if(!decoded)return;
  if(decoded.reader&&this.ready()&&ticket.ownerEpoch===this.ownerEpoch()){
   const presented={ticket,reader:decoded.reader};
   this.inspectorDisplayRevision.set(null);this.state.set(presented);
   // Only the actual explicit row gesture captured before I/O may invoke
   // the default alias returned by that same exact receipt. Never on initial
   // load, refresh, programmatic reselect or a different owner/read.
   if(ticket.defaultRequested&&decoded.reader.defaultHandle)this.issue(presented,decoded.reader.defaultHandle);
  }
  return decoded.metadata;
 }
 /** Forward only genuine user activation from a presented attachment row.
  * The native host still independently consumes the one-use exact source
  * witness and current physical surface permit. The boolean means issued,
  * never "opened": transport failure/result absence do not restore choices. */
 openDocument(serial:number,handle:string,event:Pick<Event,'isTrusted'>):boolean{
  const p=this.state();
  if(!event.isTrusted||!p||serial!==p.ticket.serial)return false;
  return this.issue(p,handle);
 }
 openDefault(serial:number,event:Pick<Event,'isTrusted'>):boolean{
  const p=this.state();
  if(!event.isTrusted||!p||serial!==p.ticket.serial||p.reader.defaultHandle===undefined)return false;
  return this.issue(p,p.reader.defaultHandle);
 }
 private clearPending():void{
  if(this.receiptTimer!==undefined)clearTimeout(this.receiptTimer);
  this.receiptTimer=undefined;this.pending=undefined;this.openingState.set(false);
 }
 private clearNotice():void{
  if(this.noticeTimer!==undefined)clearTimeout(this.noticeTimer);
  this.noticeTimer=undefined;this.noticeState.set(null);
 }
 private settle(requestId:number,outcome:ReaderAdmission):void{
  if(this.disposed||this.pending!==requestId)return;
  this.clearPending();this.clearNotice();
  // Admission is not a verified loaded page. On transport uncertainty the
  // user may make a fresh selection, never replay the retired wire.
  this.lastAdmission.set(outcome);
  if(outcome!=='admitted'){
   this.noticeState.set(outcome);
   this.noticeTimer=setTimeout(()=>{this.noticeTimer=undefined;this.noticeState.set(null);},OPEN_NOTICE_MS);
  }
 }
 private issue(p:Presented,handle:string):boolean{
  if(this.disposed||!this.port||this.state()!==p||!this.ready()||p.ticket.ownerEpoch!==this.ownerEpoch()||
   this.pending!==undefined||this.requests>=Number.MAX_SAFE_INTEGER)return false;
  const wire=nativeReaderOpen(p.reader,handle,this.requests+1);if(!wire)return false;
  this.requests++;this.state.set(null);this.inspectorDisplayRevision.set(null);this.clearNotice();this.pending=wire.requestId;this.openingState.set(true);this.lastAdmission.set(null);
  this.receiptTimer=setTimeout(()=>this.settle(wire.requestId,'unavailable'),OPEN_RECEIPT_MS);
  try{this.port.postMessage(wire);}catch{this.settle(wire.requestId,'unavailable');}
  return true;
 }
}
