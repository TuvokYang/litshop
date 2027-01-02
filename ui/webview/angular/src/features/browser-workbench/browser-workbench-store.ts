import {NATIVE_TASK_OWNER,nativeTaskSelectionFromResearch,nativeTaskSelectionFromCoordinator,nativeTaskSelectionFromChat,type NativeTaskSelectionHint,type NativeTaskSelection,type NativeTaskRefreshReason} from '../native-workbench/native-task-owner';
import {NativeTaskRefreshBus} from '../native-workbench/native-task-refresh';
import { Subject } from 'rxjs';
import type { SidebarProjection, SidebarIntent } from './sidebar/sidebar-store';
import type { MenuAvailability } from '../../shared/workbench-chrome/menubar-store';
import { DOCUMENT } from '@angular/common';
import { computed, DestroyRef, effect, inject, Injectable, InjectionToken, signal } from '@angular/core';
import { BROWSER_READ_HOST, ReadOnlyLibraryPort } from '../../core/read-only-library-port';
import { parsePreviewSelection, previewErrorCategory, type BrowserCapabilities, type PreviewSelection, type ProjectPage, type ResearchProject, type IndependentChatPage, type IndependentChatSummary } from '../../../../src/browser-host.js';
import { decodeLibraryHostMessage, matchLibraryIntent, type LibraryHostMessage, type LibraryIntent } from '../../../../src/library-contracts.js';
import type { TaskCardDetailQuery } from '../../../../src/task-card-details.js';
import type { EvidenceQuery } from '../../../../src/research-evidence-presentation.js';
import { boardSequence } from '../../../../src/board-event-journal.js';
import type { CommandEnvelope, HostMessage, ResearchSnapshot } from '../../../../src/contracts.js';
import type { CoordinatorSnapshot } from '../../../../src/coordinator-presentation.js';
import type { CoordinatorHistorySnapshot, TaskHistorySnapshot } from '../../../../src/coordinator-history-presentation.js';
import { appendStandaloneHistory, type StandaloneHistory } from '../../../../src/chat-history-assembly.js';
import { matchHandoffNavigation, matchHandoffDetail, type HandoffHistory, type HandoffQuery, type HandoffNavigation, type HandoffDetailQuery } from '../../../../src/handoff-presentation.js';
import type { NotificationCategory, NotificationSource } from '../../../../src/browser-notifications.js';
import {NativeReaderStore} from '../native-reader';
import type {SidebarReferenceActivation} from './sidebar/sidebar-store';
import type {LibraryReferenceActivation} from '../library/library-store';

type ProjectIndexPage=ProjectPage&{readonly nextToken?:string};
type NativeProjectRead=BrowserCapabilities&{readonly researchPagination?:true};
interface NativeProjectPager {
 projectsPage(token:string,signal:AbortSignal):Promise<ProjectIndexPage>;
}
export type BrowserMode='library'|'research';
export type BrowserResearchView='none'|'board'|'task'|'coordinator'|'chat';
export interface BrowserSelectionStorage {getItem(key:string):string|null;setItem(key:string,value:string):void;removeItem(key:string):void;}
export const BROWSER_SELECTION_STORAGE=new InjectionToken<BrowserSelectionStorage|null>('Opaque preview selection storage',{
 factory:()=>{try{return inject(DOCUMENT).defaultView?.sessionStorage??null;}catch{return null;}},
});
const selectionKey='litshop-preview-selection-v1';

/** A single mount, one scoped read-only owner. All native data comes through
 * BrowserReadHost (strict bounded decoder), or its shared library port.
 * Neither this service nor the renderer acquires an Agent/writer channel. */
@Injectable()
export class BrowserWorkbenchStore {
 private readonly backend=inject(BROWSER_READ_HOST);
 private readonly nativeTask=inject(NATIVE_TASK_OWNER,{optional:true});
 private readonly nativeReader=inject(NativeReaderStore,{optional:true});
 private readonly nativeRefresh=inject(NativeTaskRefreshBus,{optional:true});
 private refreshWanted=false;
 private refreshTimer?:ReturnType<typeof setTimeout>;
 private readonly library=inject(ReadOnlyLibraryPort);
 private readonly storage=inject(BROWSER_SELECTION_STORAGE);
 private readonly lifetime=inject(DestroyRef);
 private readonly liveMode=signal<BrowserMode>('library');
 private readonly capabilities=signal<BrowserCapabilities|null>(null);
 private readonly requestBusy=signal(false);
 private readonly settingsLease=signal<object|null>(null);
 private readonly currentLocale=signal<'zh-CN'|'en-US'>('zh-CN');
 private readonly libraryEpoch=signal(0);
 private readonly libraryProjection=signal<LibraryHostMessage|null>(null);
 private readonly researchEpoch=signal(0);
 private mountedResearchKey:string|undefined;
 private readonly projectPage=signal<ProjectIndexPage|null>(null);
 private readonly projectDepth=signal(0);
 private readonly projectIndexEpoch=signal(0);
 private projectPageAuthority=false;
 private readonly selectedProject=signal<ResearchProject|null>(null);
 private readonly scopedProject=signal<ResearchSnapshot|null>(null);
 private readonly selectedTask=signal<ResearchSnapshot|null>(null);
 private readonly scopedResearch=signal<HostMessage|null>(null);
 private readonly selectedResearchView=signal<BrowserResearchView>('none');
 private readonly coordinatorScope=signal<CoordinatorSnapshot|null>(null);
 private readonly coordinatorRecord=signal<CoordinatorHistorySnapshot|null>(null);
 private readonly taskRecord=signal<TaskHistorySnapshot|null>(null);
 private readonly handoffRecord=signal<HandoffHistory|null>(null);
 private readonly chatPage=signal<IndependentChatPage|null>(null);
 private readonly chatRecord=signal<StandaloneHistory|null>(null);
 private active?:AbortController;
 private boardPoll?:AbortController;
 private boardReadReady=false;
 private closed=false;
 private started=false;
 private previousPortError:NotificationCategory|null=null;
 private openedMode?:BrowserMode;
 private readonly notificationOutput=new Subject<{category:NotificationCategory;source:NotificationSource;time:number}>();
 readonly notificationEvents=this.notificationOutput.asObservable();

 readonly mode=this.liveMode.asReadonly();
 readonly caps=this.capabilities.asReadonly();
 readonly busy=computed(()=>!!this.settingsLease()||this.requestBusy()||!!this.nativeTask?.pending()||this.mode()==='library'&&(this.library.status()==='loading'||!!this.nativeReader?.opening()));
 readonly readerNotice=computed(()=>{
  const n=this.nativeReader?.notice();if(!n)return null;
  return this.locale()==='en-US'?(n==='rejected'?'Document could not be opened. Select again.':'Document open was not confirmed. Select again.'):(n==='rejected'?'未能打开文献，请重新选择。':'未确认文献已打开，请重新选择。');
 });
 readonly canOpenReference=computed(()=>this.mode()==='library'&&this.caps()?.libraryTree===true&&
  this.nativeReader?.connected()===true&&typeof (this.backend as {selectItemFromUser?:unknown}).selectItemFromUser==='function');
 readonly locale=this.currentLocale.asReadonly();
 readonly libraryScopes=computed(()=>[{epoch:this.libraryEpoch(),message:this.libraryProjection()}]);
 readonly libraryStatus=this.library.status;
 readonly libraryError=this.library.error;
 readonly libraryResult=this.library.result;
 readonly libraryPrevious=this.library.previousRevision;
 readonly menuAvailability=computed<MenuAvailability>(()=>({revision:this.libraryEpoch()+this.researchEpoch(),actions:this.mode()==='library'?['library','research','inspector']:['library','research']}));
 readonly researchScopes=computed(()=>[{epoch:this.researchEpoch(),message:this.scopedResearch()}]);
 readonly researchMessage=this.scopedResearch.asReadonly();
 readonly researchView=this.selectedResearchView.asReadonly();
 readonly projects=this.projectPage.asReadonly();
 readonly projectPageDepth=this.projectDepth.asReadonly();
 readonly project=this.selectedProject.asReadonly();
 readonly projectSnapshot=this.scopedProject.asReadonly();
 readonly taskSnapshot=this.selectedTask.asReadonly();
 readonly coordinator=this.coordinatorScope.asReadonly();
 readonly coordinatorHistory=this.coordinatorRecord.asReadonly();
 readonly taskHistory=this.taskRecord.asReadonly();
 readonly handoffs=this.handoffRecord.asReadonly();
 readonly chats=this.chatPage.asReadonly();
 readonly chatHistory=this.chatRecord.asReadonly();

 readonly sidebarProjection=computed<SidebarProjection>(()=>{
  const actual=this.caps();
  // The backend may support an independently approved chat creation route,
  // but this workbench intentionally exposes only read capabilities.
  const readonlyCaps=actual?{...actual,independentChatCreate:undefined}:undefined;
  const result=this.libraryResult(),tree=this.library.collectionTree(),collection=this.library.selectedCollection();
  const message=this.libraryProjection(),snapshot=message?.type==='library.snapshot'?message.snapshot:undefined;
  const native=this.mode()==='library'&&actual?.libraryTree===true;
  const libraryPage=native&&snapshot?.mode==='list_detail'?{
   scopeKey:JSON.stringify([tree?.treeOwner??'',tree?.organizationRevision??'',collection?.collection??(result.root?'results':'all')]),
   snapshot,...(this.libraryPrevious()===snapshot.viewRevision?{previousRevision:snapshot.viewRevision}:{})}:undefined;
  const child=native?this.nativeReader?.view():undefined;
  const readerChildren=libraryPage&&child&&snapshot?.selectedItemId===child.itemId&&snapshot?.detail?.summary.revision===child.itemRevision?child:undefined;
  return {epoch:this.libraryEpoch()+this.researchEpoch()+this.projectIndexEpoch(),mode:this.mode(),locale:this.locale(),
   capabilities:readonlyCaps,projectPage:this.projects()??undefined,project:this.project()??undefined,
   projectPaging:this.nativeProjectPager()?{depth:this.projectDepth(),nextToken:this.projectDepth()<128?this.projects()?.nextToken:undefined}:undefined,
   projectSnapshot:this.projectSnapshot()??undefined,coordinator:this.coordinator()??undefined,
   selectedTask:this.taskSnapshot()?.taskId,coordinatorSelected:this.researchView()==='coordinator',
   chatPage:this.chats()??undefined,selectedChat:this.chatHistory()?.summary,resultRoot:result.root,
   resultUnverified:result.unverified,collectionTree:tree??undefined,selectedCollection:collection??undefined,libraryPage,readerChildren,nativeReferenceAvailable:this.canOpenReference(),busy:this.busy()};
 });
 sidebarIntent(intent:SidebarIntent):boolean{
  const shown=this.sidebarProjection();
  if(intent.epoch!==shown.epoch||shown.busy)return false;
  switch(intent.kind){
   case 'inspect-reference':{
    const selection=this.sidebarReferenceIntent(intent,shown);
    return !!selection&&this.libraryIntent(selection,this.libraryEpoch());
   }
   case 'open-reference':case 'open-reference-child':return false; // only the dedicated local trusted activation below
   case 'more-references':case 'previous-references':{
    const page=shown.libraryPage;
    if(this.mode()!=='library'||!page||page.scopeKey!==intent.scopeKey||page.snapshot.viewRevision!==intent.viewRevision)return false;
    if(intent.kind==='previous-references')return this.previousLibrary(intent.viewRevision,this.libraryEpoch());
    if(!page.snapshot.hasMore)return false;
    return this.libraryIntent({version:1,type:'library.intent',requestId:'sidebar-page',expectedViewRevision:page.snapshot.viewRevision,command:{kind:'load_more'}},this.libraryEpoch());
   }
   case 'library-all':if(this.mode()!=='library')return false;this.openAllLiterature();return true;
   case 'select-collection':if(this.mode()!=='library'||!shown.capabilities?.libraryTree)return false;return this.library.openCollection(intent.selection);
   case 'more-collections':{
    const tree=shown.collectionTree;if(this.mode()!=='library'||!shown.capabilities?.libraryTree||!tree||tree.treeOwner!==intent.treeOwner||tree.organizationRevision!==intent.organizationRevision||tree.nextToken!==intent.token)return false;
    return this.library.moreCollections(tree,intent.token);
   }
   case 'refresh-collections':if(this.mode()!=='library'||!shown.capabilities?.libraryTree||shown.collectionTree)return false;return this.library.refreshCollections();
   case 'library-results':if(this.mode()!=='library'||!shown.capabilities?.sealedResearchResultList)return false;this.openSealedResults();return true;
   case 'more-projects':if(intent.depth!==shown.projectPaging?.depth||intent.cursor!==shown.projectPaging?.nextToken)return false;void this.nextProjects(intent.cursor,intent.depth);return true;
   case 'previous-projects':if(intent.depth!==shown.projectPaging?.depth||intent.depth<=0)return false;void this.previousProjects(intent.depth);return true;
   case 'select-project':if(!shown.projectPage?.projects.includes(intent.project))return false;void this.selectProject(intent.project);return true;
   case 'select-task':{
    const task=shown.projectSnapshot?.progress?.tasks?.find(t=>t.id===intent.taskId);
    if(intent.project!==shown.project||intent.viewRevision!==shown.projectSnapshot?.revision||!task||(intent.taskRevision!==undefined&&task.taskRevision!==intent.taskRevision))return false;
    void this.selectTask(intent.taskId);return true;
   }
   case 'select-coordinator':{
    const current=shown.coordinator;
    if(intent.project!==shown.project||!current?.main||current.main.conversationId!==intent.conversationId||current.main.revision!==intent.coordinatorRevision||current.viewRevision!==intent.viewRevision)return false;
    void this.selectCoordinator();return true;
   }
   case 'select-chat':if(!shown.chatPage?.chats.includes(intent.chat))return false;void this.selectChat(intent.chat);return true;
   case 'more-chats':if(intent.cursor!==shown.chatPage?.nextBefore)return false;void this.loadMoreChats();return true;
   case 'create-chat':return false;
  }
 }

 constructor(){
  const unbind=this.library.subscribe(raw=>this.receiveLibrary(raw));
  const native=this.nativeRefresh?.events.subscribe(reason=>this.requestNativeRefresh(reason));
  this.lifetime.onDestroy(()=>{this.closed=true;this.active?.abort();this.stopBoardPoll();if(this.refreshTimer)clearTimeout(this.refreshTimer);native?.unsubscribe();unbind();this.notificationOutput.complete();});
  effect(()=>{
   const error=this.mode()==='library'?this.library.error():null;
   if(error&&error!==this.previousPortError)this.record(error,'library');
   this.previousPortError=error;
  });
 }

 private receiveLibrary(raw:unknown):void{
  if(this.closed||this.mode()!=='library')return;
  const message=decodeLibraryHostMessage(raw);if(!message)return;
  const previous=this.libraryProjection();
  if(message.type==='library.clear'){
   this.libraryEpoch.update(n=>n+1);this.libraryProjection.set(message);return;
  }
  if(previous?.type==='library.snapshot'&&previous.snapshot.viewRevision>=message.snapshot.viewRevision)return;
  this.libraryProjection.set(message);this.currentLocale.set(message.snapshot.locale);this.rememberSelection();
 }
 private record(category:NotificationCategory,source:NotificationSource):void{
  if(this.closed)return;
  this.notificationOutput.next({category,source,time:Date.now()});
 }
 private savedSelection():PreviewSelection|undefined{
  try{const raw=this.storage?.getItem(selectionKey);return raw?parsePreviewSelection(JSON.parse(raw)):undefined;}catch{return undefined;}
 }
 private currentSelection():PreviewSelection|undefined{
  const actual=this.mode()==='library'?{mode:'library',...this.library.selection()}:
   this.chatRecord()?{mode:'research',chatId:this.chatRecord()!.summary.id}:{mode:'research',projectId:this.project()?.id,
   taskId:this.researchView()==='task'?this.taskSnapshot()?.taskId:undefined,
   coordinatorId:this.researchView()==='coordinator'?this.coordinator()?.main?.conversationId:undefined};
  return parsePreviewSelection(actual);
 }
 private rememberSelection():void{
  if(this.closed)return;
  try{
   const value=this.currentSelection();
   if(value)this.storage?.setItem(selectionKey,JSON.stringify(value));else this.storage?.removeItem(selectionKey);
  }catch{/* no persistence fallback */}
 }

 private current(controller:AbortController):boolean{return !this.closed&&this.active===controller&&!controller.signal.aborted;}
 private selectedNative():NativeTaskSelection|undefined{
  if(!this.nativeTask||this.mode()!=='research')return;
  const task=this.taskSnapshot(),coordinator=this.coordinator(),history=this.chatHistory();
  if(this.researchView()==='task'&&task)return nativeTaskSelectionFromResearch(task);
  if(this.researchView()==='coordinator'&&coordinator)return nativeTaskSelectionFromCoordinator(coordinator);
  if(this.researchView()==='chat'&&history)return nativeTaskSelectionFromChat(history);
 }
 private captureNative(hint:NativeTaskSelectionHint,explicit:boolean){
  return {epoch:this.nativeTask?.epoch(),permit:explicit?this.nativeTask?.captureSelection(hint):undefined};
 }
 private async presentNative(c:AbortController,epoch:number|undefined,permit?:object):Promise<void>{
  const selection=this.selectedNative();
  if(!this.nativeTask||!this.current(c))return;
  if(!selection){this.nativeTask.unbind();return;}
  const key=JSON.stringify(selection);
  this.nativeTask.setLocale(this.locale());
  await this.nativeTask.presentVerified(epoch,selection,permit,()=>this.current(c)&&JSON.stringify(this.selectedNative())===key);
 }
 private async refreshNativeChat(id:string):Promise<void>{
  if(this.mode()!=='research'||this.researchView()!=='chat'||this.chatHistory()?.summary.id!==id)return;
  return this.work(async(signal,c)=>{
   const rows:IndependentChatSummary[]=[];let before:string|undefined,selected:IndependentChatSummary|undefined,page:IndependentChatPage|undefined;
   for(let depth=0;depth<8;depth++){
    page=await this.backend.independentChats(before,signal);if(!this.current(c))return;
    for(const row of page.chats){if(rows.some(r=>r.id===row.id)||rows.length>=256)throw Error('Invalid conversation page');rows.push(row);}
    selected=rows.find(row=>row.id===id);if(selected||!page.nextBefore)break;
    if(page.nextBefore===before)throw Error('Invalid conversation cursor');before=page.nextBefore;
   }
   if(!page||!this.current(c))return;
   this.chatPage.set({...page,chats:rows});
   if(!selected||!selected.workspaceReady){this.retireResearch();return;}
   await this.openChat(selected,signal,c);
  });
 }
 private requestNativeRefresh(reason:NativeTaskRefreshReason):void{
  if(this.closed||!this.nativeTask)return;
  if(reason==='ready')this.projectPageAuthority=false;
  this.refreshWanted=true;this.scheduleNativeRefresh();
 }
 private scheduleNativeRefresh():void{
  if(this.closed||!this.refreshWanted||this.refreshTimer!==undefined)return;
  this.refreshTimer=setTimeout(()=>{
   this.refreshTimer=undefined;if(this.closed)return;
   if(this.busy()){this.scheduleNativeRefresh();return;}
   this.refreshWanted=false;
   const actor=this.selectedNative();if(!actor)return;
   if(actor.kind==='task')void this.selectTask(actor.taskId,false);
   else if(actor.kind==='coordinator')void this.selectCoordinator(false);
   else void this.refreshNativeChat(actor.chatId);
  },120);
 }
 private async work(operation:(signal:AbortSignal,controller:AbortController)=>Promise<void>,activation?:{epoch:number|undefined;permit?:object}):Promise<void>{
  if(this.closed||this.settingsLease()||this.nativeTask?.pending())return;
  const epoch=activation?.epoch??this.nativeTask?.epoch();
  this.stopBoardPoll();this.active?.abort();const c=this.active=new AbortController(),source=this.mode();
  this.requestBusy.set(true);
  try{await operation(c.signal,c);if(this.current(c))await this.presentNative(c,epoch,activation?.permit);}catch(error){if(this.current(c))this.record(previewErrorCategory(error),source);}
  finally{if(this.current(c))this.requestBusy.set(false);this.scheduleNativeRefresh();}
 }
 private retireResearch():void{
  this.mountedResearchKey=undefined;
  this.researchEpoch.update(n=>n+1);this.scopedResearch.set({version:1,type:'research.clear'});
  this.selectedProject.set(null);this.scopedProject.set(null);this.selectedTask.set(null);this.selectedResearchView.set('none');
  this.coordinatorScope.set(null);this.coordinatorRecord.set(null);this.taskRecord.set(null);this.handoffRecord.set(null);this.chatRecord.set(null);
 }
 async start():Promise<void>{if(this.started||this.closed)return;this.started=true;const saved=this.savedSelection();await this.switchMode(saved?.mode??'library',saved);}
 async switchMode(mode:BrowserMode,restore?:PreviewSelection,restoreDepth=0):Promise<void>{
  if(this.closed||this.settingsLease()||this.nativeTask?.pending()||this.nativeReader?.opening()||this.nativeTask&&!this.nativeTask.unbind())return;
  const previous=this.openedMode;this.openedMode=mode;
  this.stopBoardPoll();this.active?.abort();this.library.suspend();this.libraryEpoch.update(n=>n+1);this.libraryProjection.set(null);
  this.retireResearch();this.projectPage.set(null);this.projectDepth.set(0);this.projectPageAuthority=false;this.chatPage.set(null);this.capabilities.set(null);this.liveMode.set(mode);
  await this.work(async(signal,c)=>{
   if(previous&&previous!==mode)await this.backend.clear(previous,signal);
   if(!this.current(c))return;
   const caps=await this.backend.capabilities(signal);if(!this.current(c))return;this.capabilities.set(caps);
   if(mode==='library'){
    const saved=restore?.mode==='library'?restore:undefined;
    if(saved?.sealedResults&&caps.sealedResearchResultList)await this.library.openSealedResults(saved.itemId);
    else{
     if(saved?.sealedResults)this.record('library-reload-reset','library');
     await this.library.openAll(saved?{token:saved.restoreToken,itemId:saved.itemId}:undefined);
    }
    return;
   }
   const located=await this.readProjectOrdinal(this.nativeProjectPager()?restoreDepth:0,signal,()=>this.current(c));if(!located||!this.current(c))return;
   this.commitIndexPage(located.page,located.depth,true);
   const projects=located.page;
   if(caps.independentChatRead){const chats=await this.backend.independentChats(undefined,signal);if(!this.current(c))return;this.chatPage.set(chats);}
   if(restore?.mode==='research'){
    const chat=restore.chatId&&this.chatPage()?.chats.find(r=>r.id===restore.chatId);
    if(chat){await this.openChat(chat,signal,c);return;}
    const project=restore.projectId&&caps.researchProgress&&projects.projects.find(p=>p.id===restore.projectId);
    if(project){const scope=await this.fetchProject(project,signal,c);if(!scope||!this.current(c))return;
     if(restore.coordinatorId&&scope.coordinator?.main?.conversationId===restore.coordinatorId)await this.openCoordinator(project,scope.scoped,scope.coordinator,restore.coordinatorId,signal,c);
     else if(restore.taskId&&scope.scoped.progress?.canSelectTask&&scope.scoped.progress.tasks?.some(t=>t.id===restore.taskId))await this.openTask(project,scope.scoped,scope.coordinator,restore.taskId,signal,c);
     else this.publishBoard(project,scope);
     return;}
   }
   this.rememberSelection();
  });
 }
 /** The tree only projects the exact current issued library page. An old
  * collection, revision or detached child button may not select anything. */
 private sidebarReferenceIntent(intent: Extract<SidebarIntent,{kind:'inspect-reference'|'open-reference'|'open-reference-child'}>,shown:SidebarProjection):LibraryIntent|undefined{
  const page=shown.libraryPage;
  if(this.mode()!=='library'||!page||shown.epoch!==intent.epoch||page.scopeKey!==intent.scopeKey||
    page.snapshot.viewRevision!==intent.viewRevision||!page.snapshot.canSelect||
    !page.snapshot.items.some(row=>row.id===intent.itemId&&row.revision===intent.itemRevision))return;
  return {version:1,type:'library.intent',requestId:'sidebar-reference',expectedViewRevision:page.snapshot.viewRevision,
   command:{kind:'select_item',itemId:intent.itemId,expectedRevision:intent.itemRevision}};
 }
 sidebarReference(activation:SidebarReferenceActivation):boolean{
  const shown=this.sidebarProjection(),intent=activation.intent;
  if(this.closed||!activation.event.isTrusted||shown.busy||this.settingsLease())return false;
  const selection=this.sidebarReferenceIntent(intent,shown);if(!selection)return false;
  if(intent.kind==='open-reference'){
    // If physical reader readiness is unavailable, ordinary metadata is
    // still useful, but do not invent or replay any default-open.
    return this.canOpenReference()?this.libraryReference({intent:selection,event:activation.event},this.libraryEpoch())
      :this.libraryIntent(selection,this.libraryEpoch());
  }
  const children=shown.readerChildren;
  if(!children||children.serial!==intent.readerSerial||children.itemId!==intent.itemId||
    children.itemRevision!==intent.itemRevision||!children.choices.some(c=>c.handle===intent.handle))return false;
  return this.nativeReader?.openDocument(intent.readerSerial,intent.handle,activation.event)??false;
 }
 libraryIntent(intent:LibraryIntent,shownEpoch:number):boolean{
  const message=this.libraryProjection();
  if(this.closed||this.settingsLease()||this.mode()!=='library'||shownEpoch!==this.libraryEpoch()||message?.type!=='library.snapshot'||this.busy())return false;
  const command=matchLibraryIntent(message.snapshot,intent);if(!command||command.kind==='review_field')return false;
  this.library.send(intent);return true;
 }
 libraryReference(activation:LibraryReferenceActivation,shownEpoch:number):boolean{
  const message=this.libraryProjection();
  if(this.closed||this.settingsLease()||!this.canOpenReference()||!activation.event.isTrusted||
    shownEpoch!==this.libraryEpoch()||message?.type!=='library.snapshot'||this.busy())return false;
  const command=matchLibraryIntent(message.snapshot,activation.intent);
  if(command?.kind!=='select_item')return false;
  this.library.send(activation.intent,activation.event);return true;
 }
 previousLibrary(expectedRevision:number,shownEpoch:number):boolean{
  return !this.closed&&this.mode()==='library'&&!this.busy()&&shownEpoch===this.libraryEpoch()
    &&this.library.previous(expectedRevision);
 }
 openSealedResults():void{if(this.mode()==='library'&&!this.settingsLease()&&this.caps()?.sealedResearchResultList&&!this.busy())this.library.openSealedResults();}
 openAllLiterature():void{if(this.mode()==='library'&&!this.settingsLease()&&!this.busy())this.library.openAll();}

 private nativeProjectPager():NativeProjectPager|undefined{
  const caps=this.caps() as NativeProjectRead|null;
  // Normal BrowserReadHost strips the private capability and offers no
  // projectsPage method. Only the admitted native subtype can paginate here.
  const owner=this.backend as typeof this.backend&Partial<NativeProjectPager>;
  return caps?.researchPagination===true&&typeof owner.projectsPage==='function'?{projectsPage:(token,signal)=>owner.projectsPage!(token,signal)}:undefined;
 }
 private async readProjectOrdinal(depth:number,signal:AbortSignal,valid:()=>boolean):Promise<{page:ProjectIndexPage;depth:number}|undefined>{
  const pager=this.nativeProjectPager();
  if(!Number.isSafeInteger(depth)||depth<0||depth>128||depth>0&&!pager||!valid())return;
  this.projectPageAuthority=false;
  let page:ProjectIndexPage=await this.backend.projects(signal),at=0;if(!valid())return;
  while(at<depth&&page.nextToken){
   if(!pager)return;
   page=await pager.projectsPage(page.nextToken,signal);if(!valid())return;
   at++;
  }
  return {page,depth:at};
 }
 /** Keep exact unchanged row identity, but never keep an old continuation
  * token after a fresh actual native page is issued. */
 private commitIndexPage(page:ProjectIndexPage,depth:number,explicit=false):ProjectIndexPage{
  const prior=this.projectPage();
  const projects=page.projects.map(row=>prior?.projects.find(old=>old.id===row.id&&old.generation===row.generation&&old.name===row.name)??row);
  const same=prior&&prior.hasMore===page.hasMore&&prior.nextToken===page.nextToken&&projects.length===prior.projects.length&&!projects.some((row,i)=>row!==prior.projects[i]);
  const next=same?prior:{...page,projects};
  this.projectPage.set(next);this.projectDepth.set(depth);this.projectPageAuthority=true;
  if(explicit)this.projectIndexEpoch.update(n=>n+1);
  return next;
 }
 private async nextProjects(cursor:string,depth:number):Promise<void>{
  const pager=this.nativeProjectPager(),prior=this.projectPage();
  if(this.mode()!=='research'||!pager||!prior||depth!==this.projectDepth()||depth>=128||prior.nextToken!==cursor)return;
  await this.work(async(signal,c)=>{
   let issued=prior;
   // An in-flight observer may already have consumed the previous page's
   // cursor while the old DOM was visible. Reissue this ordinal to obtain
   // a new token before advancing, never transmit the old DOM token.
   if(!this.projectPageAuthority){
    const fresh=await this.readProjectOrdinal(depth,signal,()=>this.current(c));if(!fresh||!this.current(c)||fresh.depth!==depth)throw Error('Research page unavailable');
    issued=fresh.page;if(!issued.nextToken){this.commitPageNavigation(issued,depth);return;}
   }
   if(!issued.nextToken)throw Error('Research page unavailable');
   this.projectPageAuthority=false;
   const page=await pager.projectsPage(issued.nextToken,signal);if(!this.current(c))return;
   this.commitPageNavigation(page,depth+1);
  });
 }
 private async previousProjects(depth:number):Promise<void>{
  if(this.mode()!=='research'||!this.nativeProjectPager()||depth!==this.projectDepth()||depth<=0)return;
  await this.work(async(signal,c)=>{
   const fresh=await this.readProjectOrdinal(depth-1,signal,()=>this.current(c));if(!fresh||!this.current(c))return;
   this.commitPageNavigation(fresh.page,fresh.depth);
  });
 }
 private commitPageNavigation(page:ProjectIndexPage,depth:number):void{
  this.commitIndexPage(page,depth,true);
  // A new project index page retires the former research scope. The
  // independent conversation view belongs to a different scope; preserve it.
  if(this.researchView()!=='chat')this.retireResearch();
  this.rememberSelection();
 }
 private async fetchProject(project:ResearchProject,signal:AbortSignal,c:AbortController):Promise<{scoped:ResearchSnapshot;coordinator:CoordinatorSnapshot|null}|undefined>{
  if(this.nativeProjectPager()&&!this.projectPageAuthority){
   const depth=this.projectDepth(),fresh=await this.readProjectOrdinal(depth,signal,()=>this.current(c));if(!fresh||!this.current(c))return;
   if(fresh.depth!==depth||!fresh.page.projects.some(p=>p.id===project.id&&p.generation===project.generation&&p.name===project.name))throw Error('Research page changed');
   this.commitIndexPage(fresh.page,depth);
  }
  const scoped=await this.backend.selectProject(project,signal);if(!this.current(c))return;
  let coordinator:CoordinatorSnapshot|null=null;
  if(this.caps()?.researchCoordinatorProgress){coordinator=await this.backend.coordinator(project,scoped,signal);if(!this.current(c))return;}
  return {scoped,coordinator};
 }
 private commitScope(project:ResearchProject,scoped:ResearchSnapshot,coordinator:CoordinatorSnapshot|null):void{
  this.selectedProject.set(project);this.scopedProject.set(scoped);this.coordinatorScope.set(coordinator);
  this.chatRecord.set(null);this.taskRecord.set(null);this.handoffRecord.set(null);this.coordinatorRecord.set(null);this.selectedTask.set(null);
 }
 private publishBoard(p:ResearchProject,scope:{scoped:ResearchSnapshot;coordinator:CoordinatorSnapshot|null}):void{
  this.commitScope(p,scope.scoped,scope.coordinator);this.publishResearch(scope.scoped,'board');this.boardReadReady=true;
 }
 private async openProject(project:ResearchProject,signal:AbortSignal,c:AbortController):Promise<void>{
  const scope=await this.fetchProject(project,signal,c);if(scope&&this.current(c))this.publishBoard(project,scope);
 }
 private publishResearch(snapshot:ResearchSnapshot,view:'board'|'task'|'coordinator'):void{
  // Preserve the actual Angular input DOM for the same logical task across
  // owner history refreshes. Only changing view/actor/generation retires it.
  const key=JSON.stringify([view,snapshot.projectId,snapshot.progress?.projectGeneration??null,view==='coordinator'?this.coordinator()?.main?.conversationId:snapshot.taskId]);
  if(this.mountedResearchKey!==key){this.mountedResearchKey=key;this.researchEpoch.update(n=>n+1);}
  if(snapshot.locale)this.currentLocale.set(snapshot.locale);
  this.scopedResearch.set({version:1,type:'research.snapshot',snapshot});
  this.selectedResearchView.set(view);this.rememberSelection();
 }
 selectProject(row:ResearchProject):Promise<void>{
  const project=this.projectPage()?.projects.find(p=>p===row);
  if(this.mode()!=='research'||!this.caps()?.researchProgress||!project)return Promise.resolve();
  return this.work(async(signal,c)=>{await this.openProject(project,signal,c);});
 }
 private async openTask(project:ResearchProject,scoped:ResearchSnapshot,coordinator:CoordinatorSnapshot|null,taskId:string,signal:AbortSignal,c:AbortController):Promise<void>{
  const snapshot=await this.backend.selectTask(project,scoped,taskId,signal);if(!this.current(c))return;
  this.commitScope(project,scoped,coordinator);this.selectedTask.set(snapshot);this.taskRecord.set(null);this.coordinatorRecord.set(null);this.handoffRecord.set(null);
  this.publishResearch(snapshot,'task');
  const attempt=snapshot.progress?.lastAttemptId;
  if(this.caps()?.researchTaskHistory&&attempt&&snapshot.progress?.attempts?.some(a=>a.id===attempt)){
   try{const history=await this.backend.taskHistory(project,snapshot,attempt,signal);if(this.current(c)&&this.taskSnapshot()===snapshot)this.taskRecord.set(history);}catch{/* no fictional history */}
  }
  if(this.current(c)&&this.taskSnapshot()===snapshot)await this.loadHandoffs({projectId:project.id,generation:project.generation,viewRevision:snapshot.revision,participant:{kind:'task',id:taskId}},signal,c);
 }
 selectTask(id:string,explicit=true):Promise<void>{
  const p=this.project(),prior=this.projectSnapshot();
  if(this.mode()!=='research'||!p||!prior?.progress?.canSelectTask||!prior.progress.tasks?.some(t=>t.id===id))return Promise.resolve();
  const activation=this.captureNative({kind:'task',projectId:p.id,generation:p.generation,taskId:id},explicit);
  return this.work(async(signal,c)=>{const scope=await this.fetchProject(p,signal,c);if(!scope||!this.current(c))return;
   if(scope.scoped.progress?.canSelectTask&&scope.scoped.progress.tasks?.some(t=>t.id===id))await this.openTask(p,scope.scoped,scope.coordinator,id,signal,c);else this.publishBoard(p,scope);
  },activation);
 }
 researchIntent(intent:CommandEnvelope,shownEpoch:number):boolean{
  const p=this.project(),s=this.projectSnapshot(),command=intent.command;
  if(this.mode()!=='research'||this.busy()||shownEpoch!==this.researchEpoch()||this.researchView()!=='board'||!p||!s||intent.version!==1||intent.type!=='research.intent'||intent.projectId!==p.id||intent.taskId!==p.id||intent.expectedRevision!==s.revision||command.kind!=='select_task'||!s.progress?.canSelectTask||!s.progress.tasks?.some(t=>t.id===command.taskId))return false;
  void this.selectTask(command.taskId);return true;
 }
 private async openCoordinator(p:ResearchProject,s:ResearchSnapshot,coordinator:CoordinatorSnapshot|null,id:string,signal:AbortSignal,c:AbortController):Promise<void>{
  if(!coordinator?.main||coordinator.main.conversationId!==id||coordinator.viewRevision!==s.revision)return;
  let history:CoordinatorHistorySnapshot|null=null;
  if(this.caps()?.researchCoordinatorHistory){history=await this.backend.coordinatorHistory(p,s,coordinator,signal);if(!this.current(c))return;}
  this.commitScope(p,s,coordinator);this.coordinatorRecord.set(history);this.taskRecord.set(null);this.selectedTask.set(null);this.handoffRecord.set(null);
  this.publishResearch(s,'coordinator');
  await this.loadHandoffs({projectId:p.id,generation:p.generation,viewRevision:s.revision,participant:{kind:'coordinator',id}},signal,c);
 }
 selectCoordinator(explicit=true):Promise<void>{
  const p=this.project(),id=this.coordinator()?.main?.conversationId;
  if(this.mode()!=='research'||!p||!id)return Promise.resolve();
  const activation=this.captureNative({kind:'coordinator',projectId:p.id,generation:p.generation,conversationId:id},explicit);
  return this.work(async(signal,c)=>{const scope=await this.fetchProject(p,signal,c);if(!scope||!this.current(c))return;
   if(scope.coordinator?.main?.conversationId===id)await this.openCoordinator(p,scope.scoped,scope.coordinator,id,signal,c);else this.publishBoard(p,scope);
  },activation);
 }
 private async loadHandoffs(query:HandoffQuery,signal:AbortSignal,c:AbortController):Promise<void>{
  if(!this.caps()?.researchHandoffHistory)return;
  try{const result=await this.backend.handoffHistory(query,signal);if(this.current(c))this.handoffRecord.set(result);}catch{/* absent, not synthetic cards */}
 }
 navigateHandoff(query:HandoffNavigation):void{
  const h=this.handoffs(),p=this.project(),q=h&&matchHandoffNavigation(h,query);if(!q||!p||this.busy()||q.projectId!==p.id||q.generation!==p.generation)return;
  if(q.target.kind==='task')void this.selectTask(q.target.id);
  else if(this.coordinator()?.main?.conversationId===q.target.id)void this.selectCoordinator();
 }
 async detailHandoff(query:HandoffDetailQuery){
  const h=this.handoffs(),q=h&&matchHandoffDetail(h,query);if(!h||!q||this.busy())return;
  try{const active=this.active,epoch=this.nativeTask?.epoch(),detail=await this.backend.handoffDetail(h,q,active?.signal);if(this.handoffs()!==h)return; if(active&&this.current(active))await this.presentNative(active,epoch);return this.handoffs()===h?detail:undefined;}catch{return undefined;}
 }
 private stopBoardPoll():void {if(this.boardPoll)this.projectPageAuthority=false;this.boardPoll?.abort();this.boardPoll=undefined;this.boardReadReady=false;}

 /** Refresh the real journal scope in place. Observer requests never claim
  * the foreground busy flag or change the mounted view/epoch. An explicit
  * selection supersedes and aborts the poll; stale continuations cannot
  * publish after a user moves to another task, chat, project or mode. */
 async pollBoard():Promise<boolean>{
  const a=this.boardAuthority(false);
  if(!a||this.boardPoll||!this.caps()?.researchProgress)return false;
  const c=this.boardPoll=new AbortController(),depth=this.projectDepth();this.boardReadReady=false;
  const valid=()=>this.boardPoll===c&&!c.signal.aborted&&this.current(a.c)&&this.mode()==='research'&&
   this.researchView()==='board'&&this.project()===a.project&&this.projectSnapshot()===a.snapshot&&!this.requestBusy();
  try{
   const fresh=await this.readProjectOrdinal(depth,c.signal,valid);if(!fresh||!valid()||fresh.depth!==depth)return false;const page=fresh.page;
   const row=page.projects.find(p=>p.id===a.project.id&&p.generation===a.project.generation);
   if(!row)return false; // no implicit transition to another generation
   const snapshot=await this.backend.selectProject(row,c.signal);if(!valid())return false;
   if(snapshot.revision<a.snapshot.revision||(snapshot.progress?.projectGeneration!==undefined&&snapshot.progress.projectGeneration!==row.generation))return false;
   let coordinator:CoordinatorSnapshot|null=null;
   if(this.caps()?.researchCoordinatorProgress){coordinator=await this.backend.coordinator(row,snapshot,c.signal);if(!valid())return false;}
   const committed=this.commitIndexPage(page,depth);
   const retained=committed.projects.find(p=>p.id===row.id&&p.generation===row.generation)!;
   this.selectedProject.set(retained);
   if(snapshot.revision!==a.snapshot.revision){
    this.scopedProject.set(snapshot);
    this.scopedResearch.set({version:1,type:'research.snapshot',snapshot});
    if(snapshot.locale)this.currentLocale.set(snapshot.locale);
   }
   const prior=this.coordinatorScope();
   if(JSON.stringify(prior)!==JSON.stringify(coordinator))this.coordinatorScope.set(coordinator);
   this.rememberSelection();this.boardReadReady=true;
   return true;
  }catch{/* Optional background preview read failed; no invented or replayed events. */return false;}
  finally{if(this.boardPoll===c)this.boardPoll=undefined;}
 }
 private boardAuthority(requireReadReady=true){const project=this.project(),snapshot=this.projectSnapshot(),c=this.active;
  return !this.closed&&!this.boardPoll&&(!requireReadReady||this.boardReadReady)&&this.mode()==='research'&&!this.busy()&&this.researchView()==='board'&&project&&snapshot&&c?{project,snapshot,c}:undefined;
 }
 async boardEvents(afterSequence:string){
  const a=this.boardAuthority();if(!a||!this.caps()?.researchProgressEvents||!boardSequence(afterSequence))return;
  try{const result=await this.backend.boardEvents(a.project,a.snapshot,afterSequence,a.c.signal);
   return this.current(a.c)&&this.boardReadReady&&!this.boardPoll&&this.projectSnapshot()===a.snapshot&&this.researchView()==='board'?result:undefined;
  }catch{return undefined;}
 }
 async taskCardDetails(query:TaskCardDetailQuery,signal?:AbortSignal){
  const a=this.boardAuthority();if(!a||!this.caps()?.researchTaskDetails)return;
  try{const result=await this.backend.taskCardDetails(a.project,a.snapshot,query,signal?AbortSignal.any([signal,a.c.signal]):a.c.signal);
   return !signal?.aborted&&this.current(a.c)&&this.boardReadReady&&!this.boardPoll&&this.projectSnapshot()===a.snapshot&&this.researchView()==='board'?result:undefined;
  }catch{return undefined;}
 }
 async researchEvidence(query:EvidenceQuery){
  const a=this.boardAuthority();if(!a||!this.caps()?.researchEvidence)return;
  try{const result=await this.backend.researchEvidence(a.project,a.snapshot,query,a.c.signal);
   return this.current(a.c)&&this.boardReadReady&&!this.boardPoll&&this.projectSnapshot()===a.snapshot&&this.researchView()==='board'?result:undefined;
  }catch{return undefined;}
 }
 private async openChat(row:IndependentChatSummary,signal:AbortSignal,c:AbortController):Promise<void>{
  const page=await this.backend.independentHistory(row,undefined,signal);if(!this.current(c))return;
  const assembled=appendStandaloneHistory(undefined,page);this.retireResearch();this.chatRecord.set(assembled);this.selectedResearchView.set('chat');this.rememberSelection();
 }
 selectChat(row:IndependentChatSummary,explicit=true):Promise<void>{
  if(this.mode()!=='research'||!this.caps()?.independentChatRead||!this.chatPage()?.chats.includes(row))return Promise.resolve();
  const activation=this.captureNative({kind:'independent',chatId:row.id},explicit);
  return this.work((signal,c)=>this.openChat(row,signal,c),activation);
 }
 loadMoreChats():Promise<void>{
  const prior=this.chatPage(),cursor=prior?.nextBefore;if(this.mode()!=='research'||!prior||!cursor)return Promise.resolve();
  return this.work(async(signal,c)=>{const page=await this.backend.independentChats(cursor,signal);if(!this.current(c)||this.chatPage()!==prior)return;
   const chats=[...prior.chats,...page.chats];if(chats.length>256||new Set(chats.map(r=>r.id)).size!==chats.length)throw Error('Invalid conversation page');
   this.chatPage.set({...page,chats});});
 }
 loadMoreHistory():Promise<void>{
  const h=this.chatHistory();if(this.mode()!=='research'||!h?.next)return Promise.resolve();
  return this.work(async(signal,c)=>{const page=await this.backend.independentHistory(h.summary,h.next,signal);if(this.current(c)&&this.chatHistory()===h)this.chatRecord.set(appendStandaloneHistory(h,page));});
 }
 /** Private settings modal occupies the same actual native read lane. */
 beginSettingsRead():boolean{
  if(this.closed||this.busy()||this.boardPoll||this.backend.hostMode!=='native-read'||!this.backend.canReadAgentSettings())return false;
  this.stopBoardPoll();this.settingsLease.set({mode:this.mode(),libraryEpoch:this.libraryEpoch(),researchEpoch:this.researchEpoch(),libraryProjection:this.libraryProjection(),actor:JSON.stringify(this.selectedNative())});
  return true;
 }
 finishSettingsRead(restore:boolean):void{
  const held=this.settingsLease() as {mode:BrowserMode;libraryEpoch:number;researchEpoch:number;libraryProjection:LibraryHostMessage|null;actor:string|undefined}|null;
  if(!held)return;
  this.settingsLease.set(null);
  if(!restore||this.closed||held.mode!==this.mode()||held.libraryEpoch!==this.libraryEpoch()||held.researchEpoch!==this.researchEpoch()||held.libraryProjection!==this.libraryProjection()||held.actor!==JSON.stringify(this.selectedNative()))return;
  if(held.mode==='library')void this.library.reselectCurrent();
  else if(this.selectedNative())void this.refresh();
  else if(this.researchView()==='board')void this.pollBoard();
  this.scheduleNativeRefresh();
 }
 canReadSettings():boolean{return !this.closed&&!this.busy()&&!this.boardPoll&&this.backend.hostMode==='native-read'&&this.backend.canReadAgentSettings();}
 async refreshSettingsCapability():Promise<boolean>{
  if(this.closed||this.busy()||this.boardPoll||this.backend.hostMode!=='native-read')return false;
  const mode=this.mode(),lib=this.libraryEpoch(),research=this.researchEpoch();
  try{const caps=await this.backend.capabilities();if(this.closed||this.busy()||this.mode()!==mode||this.libraryEpoch()!==lib||this.researchEpoch()!==research){this.backend.retireAgentSettingsRead();return false;}this.capabilities.set(caps);return this.backend.canReadAgentSettings();}catch{return false;}
 }
 async refresh():Promise<void>{
  const actor=this.selectedNative();if(actor){
   if(actor.kind==='task')return this.selectTask(actor.taskId,false);
   if(actor.kind==='coordinator')return this.selectCoordinator(false);
   return this.refreshNativeChat(actor.chatId);
  }
  const selection=this.currentSelection(),depth=this.projectDepth();await this.switchMode(this.mode(),selection,depth);
 }
}
