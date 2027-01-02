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
import { boardSequence } from '../../../../src/research-board-events.js';
import type { CommandEnvelope, HostMessage, ResearchSnapshot } from '../../../../src/contracts.js';
import type { CoordinatorSnapshot } from '../../../../src/coordinator-presentation.js';
import type { CoordinatorHistorySnapshot, TaskHistorySnapshot } from '../../../../src/coordinator-history-presentation.js';
import { appendStandaloneHistory, type StandaloneHistory } from '../../../../src/chat-history-assembly.js';
import { matchHandoffNavigation, matchHandoffDetail, type HandoffHistory, type HandoffQuery, type HandoffNavigation, type HandoffDetailQuery } from '../../../../src/handoff-presentation.js';
import type { NotificationCategory, NotificationSource } from '../../../../src/browser-notifications.js';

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
 private readonly library=inject(ReadOnlyLibraryPort);
 private readonly storage=inject(BROWSER_SELECTION_STORAGE);
 private readonly lifetime=inject(DestroyRef);
 private readonly liveMode=signal<BrowserMode>('library');
 private readonly capabilities=signal<BrowserCapabilities|null>(null);
 private readonly requestBusy=signal(false);
 private readonly currentLocale=signal<'zh-CN'|'en-US'>('zh-CN');
 private readonly libraryEpoch=signal(0);
 private readonly libraryProjection=signal<LibraryHostMessage|null>(null);
 private readonly researchEpoch=signal(0);
 private readonly projectPage=signal<ProjectPage|null>(null);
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
 readonly busy=computed(()=>this.requestBusy()||this.mode()==='library'&&this.library.status()==='loading');
 readonly locale=this.currentLocale.asReadonly();
 readonly libraryScopes=computed(()=>[{epoch:this.libraryEpoch(),message:this.libraryProjection()}]);
 readonly libraryStatus=this.library.status;
 readonly libraryError=this.library.error;
 readonly libraryResult=this.library.result;
 readonly menuAvailability=computed<MenuAvailability>(()=>({revision:this.libraryEpoch()+this.researchEpoch(),actions:this.mode()==='library'?['library','research','inspector']:['library','research']}));
 readonly researchScopes=computed(()=>[{epoch:this.researchEpoch(),message:this.scopedResearch()}]);
 readonly researchMessage=this.scopedResearch.asReadonly();
 readonly researchView=this.selectedResearchView.asReadonly();
 readonly projects=this.projectPage.asReadonly();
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
  const result=this.libraryResult();
  return {epoch:this.libraryEpoch()+this.researchEpoch(),mode:this.mode(),locale:this.locale(),
   capabilities:readonlyCaps,projectPage:this.projects()??undefined,project:this.project()??undefined,
   projectSnapshot:this.projectSnapshot()??undefined,coordinator:this.coordinator()??undefined,
   selectedTask:this.taskSnapshot()?.taskId,coordinatorSelected:this.researchView()==='coordinator',
   chatPage:this.chats()??undefined,selectedChat:this.chatHistory()?.summary,resultRoot:result.root,
   resultUnverified:result.unverified,busy:this.busy()};
 });
 sidebarIntent(intent:SidebarIntent):boolean{
  const shown=this.sidebarProjection();
  if(intent.epoch!==shown.epoch||shown.busy)return false;
  switch(intent.kind){
   case 'library-all':if(this.mode()!=='library')return false;this.openAllLiterature();return true;
   case 'library-results':if(this.mode()!=='library'||!shown.capabilities?.sealedResearchResultList)return false;this.openSealedResults();return true;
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
  this.lifetime.onDestroy(()=>{this.closed=true;this.active?.abort();this.stopBoardPoll();unbind();this.notificationOutput.complete();});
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
 private async work(operation:(signal:AbortSignal,controller:AbortController)=>Promise<void>):Promise<void>{
  if(this.closed)return;
  this.stopBoardPoll();this.active?.abort();const c=this.active=new AbortController(),source=this.mode();
  this.requestBusy.set(true);
  try{await operation(c.signal,c);}catch(error){if(this.current(c))this.record(previewErrorCategory(error),source);}
  finally{if(this.current(c))this.requestBusy.set(false);}
 }
 private retireResearch():void{
  this.researchEpoch.update(n=>n+1);this.scopedResearch.set({version:1,type:'research.clear'});
  this.selectedProject.set(null);this.scopedProject.set(null);this.selectedTask.set(null);this.selectedResearchView.set('none');
  this.coordinatorScope.set(null);this.coordinatorRecord.set(null);this.taskRecord.set(null);this.handoffRecord.set(null);this.chatRecord.set(null);
 }
 async start():Promise<void>{if(this.started||this.closed)return;this.started=true;const saved=this.savedSelection();await this.switchMode(saved?.mode??'library',saved);}
 async switchMode(mode:BrowserMode,restore?:PreviewSelection):Promise<void>{
  if(this.closed)return;
  const previous=this.openedMode;this.openedMode=mode;
  this.stopBoardPoll();this.active?.abort();this.library.suspend();this.libraryEpoch.update(n=>n+1);this.libraryProjection.set(null);
  this.retireResearch();this.projectPage.set(null);this.chatPage.set(null);this.capabilities.set(null);this.liveMode.set(mode);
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
   const projects=await this.backend.projects(signal);if(!this.current(c))return;this.projectPage.set(projects);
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
 libraryIntent(intent:LibraryIntent,shownEpoch:number):boolean{
  const message=this.libraryProjection();
  if(this.closed||this.mode()!=='library'||shownEpoch!==this.libraryEpoch()||message?.type!=='library.snapshot'||this.requestBusy())return false;
  const command=matchLibraryIntent(message.snapshot,intent);if(!command||command.kind==='review_field')return false;
  this.library.send(intent);return true;
 }
 openSealedResults():void{if(this.mode()==='library'&&this.caps()?.sealedResearchResultList&&!this.requestBusy())this.library.openSealedResults();}
 openAllLiterature():void{if(this.mode()==='library'&&!this.requestBusy())this.library.openAll();}

 private async fetchProject(project:ResearchProject,signal:AbortSignal,c:AbortController):Promise<{scoped:ResearchSnapshot;coordinator:CoordinatorSnapshot|null}|undefined>{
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
  this.researchEpoch.update(n=>n+1);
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
 selectTask(id:string):Promise<void>{
  const p=this.project(),prior=this.projectSnapshot();
  if(this.mode()!=='research'||!p||!prior?.progress?.canSelectTask||!prior.progress.tasks?.some(t=>t.id===id))return Promise.resolve();
  return this.work(async(signal,c)=>{const scope=await this.fetchProject(p,signal,c);if(!scope||!this.current(c))return;
   if(scope.scoped.progress?.canSelectTask&&scope.scoped.progress.tasks?.some(t=>t.id===id))await this.openTask(p,scope.scoped,scope.coordinator,id,signal,c);else this.publishBoard(p,scope);
  });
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
 selectCoordinator():Promise<void>{
  const p=this.project(),id=this.coordinator()?.main?.conversationId;
  if(this.mode()!=='research'||!p||!id)return Promise.resolve();
  return this.work(async(signal,c)=>{const scope=await this.fetchProject(p,signal,c);if(!scope||!this.current(c))return;
   if(scope.coordinator?.main?.conversationId===id)await this.openCoordinator(p,scope.scoped,scope.coordinator,id,signal,c);else this.publishBoard(p,scope);
  });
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
  try{const detail=await this.backend.handoffDetail(h,q,this.active?.signal);return this.handoffs()===h?detail:undefined;}catch{return undefined;}
 }
 private stopBoardPoll():void {this.boardPoll?.abort();this.boardPoll=undefined;this.boardReadReady=false;}

 /** Refresh the real journal scope in place. Observer requests never claim
  * the foreground busy flag or change the mounted view/epoch. An explicit
  * selection supersedes and aborts the poll; stale continuations cannot
  * publish after a user moves to another task, chat, project or mode. */
 async pollBoard():Promise<boolean>{
  const a=this.boardAuthority(false);
  if(!a||this.boardPoll||!this.caps()?.researchProgress)return false;
  const c=this.boardPoll=new AbortController();this.boardReadReady=false;
  const valid=()=>this.boardPoll===c&&!c.signal.aborted&&this.current(a.c)&&this.mode()==='research'&&
   this.researchView()==='board'&&this.project()===a.project&&this.projectSnapshot()===a.snapshot&&!this.requestBusy();
  try{
   const page=await this.backend.projects(c.signal);if(!valid())return false;
   const row=page.projects.find(p=>p.id===a.project.id&&p.generation===a.project.generation);
   if(!row)return false; // no implicit transition to another generation
   const snapshot=await this.backend.selectProject(row,c.signal);if(!valid())return false;
   if(snapshot.revision<a.snapshot.revision||(snapshot.progress?.projectGeneration!==undefined&&snapshot.progress.projectGeneration!==row.generation))return false;
   let coordinator:CoordinatorSnapshot|null=null;
   if(this.caps()?.researchCoordinatorProgress){coordinator=await this.backend.coordinator(row,snapshot,c.signal);if(!valid())return false;}
   const previousPage=this.projectPage();
   // Maintain identity of unchanged rows, including their opaque selection
   // handles. The validated fresh page may add, rename or remove other rows.
   const projects=page.projects.map(p=>previousPage?.projects.find(old=>old.id===p.id&&old.generation===p.generation&&old.name===p.name)??p);
   if(!previousPage||page.hasMore!==previousPage.hasMore||projects.length!==previousPage.projects.length||
    projects.some((p,i)=>p!==previousPage.projects[i]))this.projectPage.set({...page,projects});
   const retained=projects.find(p=>p.id===row.id&&p.generation===row.generation)!;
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
 selectChat(row:IndependentChatSummary):Promise<void>{
  if(this.mode()!=='research'||!this.caps()?.independentChatRead||!this.chatPage()?.chats.includes(row))return Promise.resolve();
  return this.work((signal,c)=>this.openChat(row,signal,c));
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
 async refresh():Promise<void>{
  const selection=this.currentSelection();await this.switchMode(this.mode(),selection);
 }
}
