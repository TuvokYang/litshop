import { computed, DestroyRef, effect, inject, Injectable, signal, untracked } from '@angular/core';
import { Subject } from 'rxjs';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent, type LibraryItemSummary, type LibrarySnapshot } from '../../../../src/library-contracts.js';
import { NativeReaderStore, type NativeReaderKind } from '../native-reader';
import { NATIVE_LIBRARY_READS, NativeLibraryReadError, type NativeLibraryCapability, type NativeLibraryPage, type NativeLibraryErrorCode } from './native-library-read';

type Root='library'|'results';
const icon:Record<NativeReaderKind,string>={pdf:'icons/pdf.svg',publication:'icons/document.svg',epub:'icons/document.svg',rich_note:'icons/note.svg'};
const kindLabels:Record<NativeReaderKind,string>={pdf:'PDF',publication:'文档',epub:'EPUB',rich_note:'笔记'};

/** Own one native library content surface; attach exact reader witnesses to
 * actual selected details and let existing Angular LibraryPanel own DOM. */
@Injectable()
export class NativeReaderOwnerStore{
 private readonly host=inject(NATIVE_LIBRARY_READS);
 private readonly reader=inject(NativeReaderStore);
 private readonly lifetime=inject(DestroyRef);
 private readonly message=signal<LibraryHostMessage|null>(null);
 private readonly epoch=signal(0);
 private readonly loading=signal(false);
 private readonly failure=signal<NativeLibraryErrorCode|null>(null);
 private readonly currentLocale=signal<'zh-CN'|'en-US'>('zh-CN');
 private readonly errorOutput=new Subject<NativeLibraryErrorCode>();
 private readonly root=signal<Root>('library');
 private readonly cap=signal<NativeLibraryCapability|null>(null);
 private readonly heldPage=signal<NativeLibraryPage|null>(null);
 private currentSnapshot?:LibrarySnapshot;
 private revision=0;
 private depth=0;
 private pageReadyEpoch=-1;
 private handledReady=0;
 private wantedReady=0;
 private started=false;
 private closed=false;
 private active?:AbortController;
 readonly scopes=computed(()=>[{epoch:this.epoch(),message:this.message()}]);
 readonly referenceAvailable=computed(()=>this.reader.connected());
 readonly status=computed(()=>({busy:this.loading()||this.reader.opening(),error:this.failure(),loaded:!!this.heldPage(),locale:this.currentLocale()}));
 readonly notifications=this.errorOutput.asObservable();
 readonly readerNotice=computed(()=>{
  const n=this.reader.notice();if(!n)return null;
  return this.currentLocale()==='en-US'?(n==='rejected'?'Document could not be opened. Select again.':'Document open was not confirmed. Select again.'):(n==='rejected'?'未能打开文献，请重新选择。':'未确认文献已打开，请重新选择。');
 });

 readonly navigation=computed(()=>({root:this.root(),resultsAvailable:this.cap()?.sealedResults===true,busy:this.loading()||this.reader.opening(),locale:this.currentLocale(),moreUnavailable:!!this.heldPage()?.hasMore&&!this.heldPage()?.nextToken,unverified:this.heldPage()?.unverified}));
 readonly attachments=computed(()=>{
  const view=this.reader.view(),en=this.currentLocale()==='en-US';
  return view?{serial:view.serial,label:en?'Attachments and notes':'附件与笔记',truncated:view.truncated,moreLabel:en?'Showing partial attachment and note choices':'仅显示部分附件与笔记',
   choices:view.choices.map(choice=>({handle:choice.handle,title:choice.title,kind:choice.kind,icon:icon[choice.kind],
     typeLabel:en&&choice.kind==='publication'?'Document':en&&choice.kind==='rich_note'?'Note':kindLabels[choice.kind],label:(choice.kind==='rich_note'?(en?'Open note: ':'打开笔记：'):(en?'Open attachment: ':'打开附件：'))+choice.title}))}:null;
 });
 constructor(){
  this.lifetime.onDestroy(()=>{this.closed=true;this.active?.abort();this.reader.invalidateBeforeRead();this.errorOutput.complete();});
  effect(()=>{
   const epoch=this.reader.readinessEpoch(),ready=this.reader.connected();
   untracked(()=>{
    if(ready){if(epoch>this.handledReady)this.wantedReady=epoch;this.drainReady();}
    else this.wantedReady=0;
   });
  });
 }
 async start():Promise<void>{
  if(this.closed||this.started)return;this.started=true;
  await this.work(async signal=>{
   const caps=await this.host.capabilities(signal);if(!this.current(signal))return;this.cap.set(caps);
   await this.loadPage('library',undefined,0,undefined,true,signal);
  });
 }
 private async work(run:(signal:AbortSignal)=>Promise<void>):Promise<void>{
  if(this.closed)return;
  this.active?.abort();const c=this.active=new AbortController();this.loading.set(true);this.failure.set(null);
  try{await run(c.signal);}
  catch(e){if(this.current(c.signal)){
   const category=e instanceof NativeLibraryReadError?e.category:'projection';this.failure.set(category);this.errorOutput.next(category);
  }}finally{if(this.current(c.signal)){this.loading.set(false);this.drainReady();}}
 }
 private current(signal:AbortSignal):boolean{return !this.closed&&this.active?.signal===signal&&!signal.aborted;}
 private nextSnapshot(page:NativeLibraryPage,root:Root,detail?:LibrarySnapshot['detail'],locale=this.currentLocale()):LibrarySnapshot{
  return {viewRevision:++this.revision,locale,mode:'list_detail',items:page.items,
   ...(detail?{selectedItemId:detail.summary.id,detail}:{}),canSelect:true,canSearch:false,hasMore:!!page.nextToken,canReviewMetadata:false,
   ...(root==='results'?{resultListing:true as const}:{pageListing:true as const})};
 }
 private publish(snapshot:LibrarySnapshot):void{
  const message=decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot});
  if(message?.type!=='library.snapshot')throw new NativeLibraryReadError('projection');
  this.currentSnapshot=message.snapshot;this.currentLocale.set(message.snapshot.locale);this.message.set(message);
 }
 private publishPage(page:NativeLibraryPage,root:Root,depth:number):void{
  const old=this.heldPage(),same=old&&this.root()===root&&this.depth===depth&&old.items.length===page.items.length&&page.items.every((r,i)=>r.id===old.items[i]?.id&&r.revision===old.items[i]?.revision&&r.title===old.items[i]?.title);
  if(!same)this.epoch.update(n=>n+1);
  const detail=this.currentSnapshot?.detail;
  const retained=same&&detail&&page.items.some(row=>row.id===detail.summary.id&&row.revision===detail.summary.revision&&row.title===detail.summary.title)?detail:undefined;
  this.root.set(root);this.depth=depth;this.heldPage.set(page);
  this.publish(this.nextSnapshot(page,root,retained));
 }
 private async loadPage(root:Root,token:string|undefined,depth:number,restoreId:string|undefined,initial:boolean,signal:AbortSignal):Promise<void>{
  this.reader.invalidateBeforeRead();const ready=this.reader.readinessEpoch();
  const page=await this.host.page(root,token,signal);if(!this.current(signal))return;
  this.pageReadyEpoch=ready;this.publishPage(page,root,depth);
  const row=restoreId!==undefined?page.items.find(r=>r.id===restoreId):initial?page.items[0]:undefined;
  if(row)await this.selectRow(row,signal);
  else this.finishReady(ready);
 }
 private async selectRow(row:LibraryItemSummary,signal:AbortSignal,activation?:Event):Promise<void>{
  const s=this.currentSnapshot,page=this.heldPage();if(!s||!page||this.pageReadyEpoch!==this.reader.readinessEpoch())return;
  const intent:LibraryIntent={version:1,type:'library.intent',expectedViewRevision:s.viewRevision,requestId:'native-library-'+s.viewRevision,command:{kind:'select_item',itemId:row.id,expectedRevision:row.revision}};
  const ticket=this.reader.beginSelection(s,intent,activation);if(!ticket)throw new NativeLibraryReadError('projection');
  const raw=await this.host.select(row,signal);if(!this.current(signal))return;
  const detail=this.reader.completeSelection(ticket,raw);
  if(!detail?.snapshot.detail)throw new NativeLibraryReadError('projection');
  const displayed=this.nextSnapshot(page,this.root(),detail.snapshot.detail,detail.snapshot.locale);
  this.reader.bindInspectorPresentation(detail.snapshot,displayed);this.publish(displayed);this.finishReady(ticket.ownerEpoch);
 }
 private finishReady(epoch:number):void{
  if(this.reader.connected()&&epoch===this.reader.readinessEpoch()&&this.pageReadyEpoch===epoch){this.handledReady=Math.max(this.handledReady,epoch);if(this.wantedReady<=epoch)this.wantedReady=0;}
 }
 /** Host ready/conceal resumes are scope boundaries, not permission to reuse
  * an old page token or reader alias. Reissue exact ordinal of the currently
  * viewed page using new tokens, preserve selected opaque item ID only. */
 private drainReady():void{
  if(this.closed||!this.started||this.loading()||!this.cap()||!this.reader.connected()||this.wantedReady<=this.handledReady)return;
  const requested=this.wantedReady;this.wantedReady=0;
  const root=this.root(),depth=this.depth,itemId=this.currentSnapshot?.selectedItemId;
  // One attempt per ready edge; no automatic retry loop on errors.
  this.handledReady=requested;
  void this.work(async signal=>{
   this.reader.invalidateBeforeRead();
   if(depth>128)throw new NativeLibraryReadError('http-stale');
   let page=await this.host.page(root,undefined,signal),at=0;
   if(!this.current(signal)||requested!==this.reader.readinessEpoch())return;
   while(at<depth&&page.nextToken){
    page=await this.host.page(root,page.nextToken,signal);if(!this.current(signal)||requested!==this.reader.readinessEpoch())return;at++;
   }
   this.pageReadyEpoch=requested;
   this.publishPage(page,root,at);
   const row=itemId===undefined?undefined:page.items.find(r=>r.id===itemId);
   if(row)await this.selectRow(row,signal);
  });
 }
 dispatch(intent:LibraryIntent,shownEpoch:number,activation?:Event):boolean{
  const s=this.currentSnapshot,page=this.heldPage();
  if(this.closed||!s||!page||this.loading()||this.reader.opening()||shownEpoch!==this.epoch()||this.pageReadyEpoch!==this.reader.readinessEpoch())return false;
  const command=matchLibraryIntent(s,intent);if(!command)return false;
  if(command.kind==='select_item'){
   const row=page.items.find(r=>r.id===command.itemId&&r.revision===command.expectedRevision);
   if(!row)return false;
   void this.work(signal=>this.selectRow(row,signal,activation));return true;
  }
  if(command.kind==='load_more'&&page.nextToken){
   void this.work(signal=>this.loadPage(this.root(),page.nextToken,this.depth+1,undefined,true,signal));return true;
  }
  return false; // no search/edit or guessed native command in this lane.
 }
 openRoot(root:Root):void{
  if(this.closed||this.loading()||this.reader.opening()||!this.cap()||(root==='results'&&!this.cap()?.sealedResults))return;
  void this.work(signal=>this.loadPage(root,undefined,0,undefined,true,signal));
 }
 retry():void{
  if(this.closed||this.loading()||this.reader.opening())return;
  if(!this.cap()){this.started=false;void this.start();return;}
  this.openRoot(this.root());
 }
 openAttachment(serial:number,handle:string,event:Event):boolean{
  return !this.closed&&!this.loading()&&this.reader.openDocument(serial,handle,event);
 }
}
