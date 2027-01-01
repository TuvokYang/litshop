// Actual development browser frontend. No fixtures, no VS Code APIs; native
// server translates fixed read-only same-origin HTTP into the real litshopd RPC.
import {LibraryView} from './library-view.js';
import {matchLibraryIntent,type LibrarySnapshot,type LibraryIntent,type LibraryItemSummary} from './library-contracts.js';
import {ResearchView} from './research-view.js';
import {IndependentChatView,appendStandaloneHistory,type StandaloneHistory} from './independent-chat-view.js';
import type {CoordinatorHistorySnapshot} from './coordinator-history-presentation.js';
import {matchHandoffNavigation,matchHandoffDetail,type HandoffHistory,type HandoffQuery,type HandoffNavigation,type HandoffDetailQuery} from './handoff-presentation.js';
import type {CoordinatorSnapshot} from './coordinator-presentation.js';
import {AgentSettingsView} from './agent-settings-view.js';
import {mountNativeAgentSettingsFromReadHost,connectNativeAgentSettingsClear} from './native-agent-settings-owner.js';
import {ResearchBoardShell,projectBoardProjection} from './research-board-shell.js';
import {createBoardGraphMount} from './research-board-graph.js';
import {layoutTopologyForViewport,topologyFitScale,routeTopologyEdge,type TopologyLayout} from './topology-layout.js';
import {createBoardTrackMount,projectBoardEvents,type BoardStreamRecord} from './research-board-events.js';
import {taskDisplayTitle,type CommandEnvelope,type ResearchSnapshot} from './contracts.js';
import {BrowserNotificationInbox,NativeNotificationInbox,connectNativeWorkbenchNotifications,notificationText,notificationSource,notificationFocusAfterUpdate,type NativeNotificationPort,type NativeWorkbenchNotificationTransport,type NotificationFocus} from './browser-notifications.js';
import {BrowserReadHost,workbenchHostMode,previewErrorCategory,parsePreviewSelection,refreshedStylesheet,reissueIndexPage,type BrowserReadHostMode,type AssetsVersion,type PreviewSelection,type BrowserCapabilities,type LibraryPage,type SealedResultLibraryPage,type ProjectPage,type ResearchProject,type IndependentChatPage,type IndependentChatSummary} from './browser-host.js';
import {WorkbenchMenuDispatcher,connectNativeWorkbenchMenu,type NativeWorkbenchMenuTransport} from './workbench-menu.js';
import {connectNativeReader,type NativeReaderTransport} from './native-reader-transport.js';
import {connectNativeTask,type NativeTaskTransport,type NativeTaskTransportEdge} from './native-task-transport.js';
import {decodeNativeTaskSelection,type NativeTaskSelection,type NativeTaskSnapshot} from './native-task-port.js';
type Mode='library'|'research';
type SettingsReadRestore={
 surface:object;started:boolean;
 task?:{epoch:number;selection:NativeTaskSelection;view:ResearchView|IndependentChatView};
 reader?:{epoch:number;row:LibraryItemSummary;view:LibraryView;resultRoot:boolean;depth:number};
};
type NativeSettingsModal={dialog:HTMLDialogElement;heading:HTMLElement;close:HTMLButtonElement;owner:AbortController;dispose:()=>void;ready:Promise<boolean>;restore:SettingsReadRestore;settled:boolean;editor?:HTMLButtonElement;editorRequested:boolean};
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const button=(text:string,action:()=>void,cls='')=>{const b=el('button',cls,text);b.type='button';b.onclick=action;return b};
export type BrowserWorkbenchHost=BrowserReadHostMode;
export class BrowserWorkbench{
 private caps?:BrowserCapabilities;
 private mode?:Mode;
 private active?:AbortController;
 private shell=el('div','browser-shell');
 private menuBar=el('div','browser-app-menu');
 private openMenu?:number;
 private locale:'zh-CN'|'en-US'=document.documentElement.lang.startsWith('en')?'en-US':'zh-CN';
 private inspectorVisible=true;
 private readonly menuDispatcher:WorkbenchMenuDispatcher;
 private readonly nativeMenu?:NativeWorkbenchMenuTransport;
 private nativeChatCapabilityWanted=false;
 private nativeChatCatalogRefreshPending=false;
 private nativeChatCreateAnchor?:AbortController;
 private readonly nativeReader?:NativeReaderTransport;
 private readonly nativeTask?:NativeTaskTransport;
 private taskRefreshPending=false;
 private taskPollTimer?:number;
 private releaseTaskReadFence?:()=>void;
 private readerRefreshEpoch?:number;
 private nav=el('nav','browser-nav');
 private sidebar=el('aside','browser-sidebar');
 private tree=el('div','browser-tree');
 private expanded=true;
 private content=el('main','browser-content');
 private status=el('div','browser-status');
 private statusFooter=el('footer','browser-global-status');
 private notifications=new BrowserNotificationInbox();
 private nativeNotifications?:NativeNotificationInbox;
 private readonly physicalNotifications?:NativeWorkbenchNotificationTransport;
 private get notificationState(){return this.host==='native-read'?this.nativeNotifications:this.notifications}
 private notificationButton?: HTMLButtonElement;
 private notificationPopover?:HTMLElement;
 private notificationTimer?:number;
 private sidebarWidth=228;
 private rowTooltip?:HTMLElement;
 private sidebarCollapsed=false;
 private settingsDialog?:HTMLDialogElement;
 private nativeSettings?:NativeSettingsModal;
 private releaseSettingsClear?:()=>void;
 private settingsCapabilityRefresh?:AbortController;
 private settingsNeedsCapability=false;
 private settingsSurfaceWitness:object={};
 private settingsReadCapture?:SettingsReadRestore;
 private libraryView?:LibraryView;
 private researchView?:ResearchView;
 private researchBoard?:ResearchBoardShell<BoardStreamRecord>;
 private boardScope?:{projectId:string;generation:string;cursor:string;baseline:boolean;entrance:boolean};
 private boardTimer?:number;
 private boardPoll?:AbortController;
 private libraryPage?:LibraryPage;
 private libraryPageDepth=0;
 private libraryResults?:SealedResultLibraryPage;private resultRoot=false;
 private librarySnapshot?:LibrarySnapshot;
 private projectPage?:ProjectPage;
 private projectPageDepth=0;
 private projectPageRefreshNeeded=false;
 private chatPage?:IndependentChatPage;
 private chatHistory?:StandaloneHistory;
 private chatView?:IndependentChatView;
 private project?:ResearchProject;
 private projectSnapshot?:ResearchSnapshot;
 private coordinatorSnapshot?:CoordinatorSnapshot;private handoffHistory?:HandoffHistory;
 private coordinatorSelected=false;
 private researchSnapshot?:ResearchSnapshot;
 private revision=0;
 private busy=false;
 private assetVersion?:AssetsVersion;
 private reloading=false;
 private disposed=false;
 private started=false;
 private assetTimer?:number;
 private readonly lifecycle=new AbortController();
 private static readonly selectionKey='litshop-preview-selection-v1';
 constructor(root:HTMLElement,private readonly backend:BrowserReadHost,private readonly host:BrowserWorkbenchHost=backend.hostMode,notifications?:NativeNotificationPort){
  if(host!==backend.hostMode||notifications&&host!=='native-read')throw Error('Workbench host mode mismatch');
  if(notifications)this.nativeNotifications=new NativeNotificationInbox(notifications,()=>{if(!this.disposed){this.renderTransient();this.updateNotification()}});
  // Actual host-pushed scoped receipt binds the existing bell, not native
  // mode or the mere presence of a JS object. No second inbox is populated.
  this.physicalNotifications=host==='native-read'&&!notifications?connectNativeWorkbenchNotifications(window,document,port=>{
   if(this.disposed)return;
   if(!this.nativeNotifications){
    this.nativeNotifications=new NativeNotificationInbox(port,()=>{if(!this.disposed){this.renderTransient();this.updateNotification()}});
    if(this.started)void this.nativeNotifications.start();
   }else if(this.started){void this.nativeNotifications.refresh();}
  },()=>{this.nativeNotifications?.invalidate()}):undefined;
  this.nativeMenu=host==='native-read'?connectNativeWorkbenchMenu(window,document,()=>{
   if(!this.disposed){this.onSettingsMenuCapability();if(this.openMenu!==undefined)this.renderMenu();if(this.mode==='research'&&this.chatPage)this.renderResearchTree();}
  },()=>this.nativeIndependentCreated()):undefined;
  this.releaseSettingsClear=host==='native-read'?connectNativeAgentSettingsClear(window,document,()=>this.retireNativeSettings()):undefined;
  this.nativeReader=host==='native-read'?connectNativeReader(window,document,edge=>this.nativeReaderEdge(edge)):undefined;
  this.nativeTask=host==='native-read'?connectNativeTask(window,document,(edge,snapshot)=>this.nativeTaskEdge(edge,snapshot)):undefined;
  if(this.nativeTask)this.releaseTaskReadFence=backend.bindNativeTaskReadFence(()=>{
   const complete=this.nativeTask?.beginRead();if(!complete)return undefined;
   // Settings GET uses the same actual noncapability read fence without
   // entering work(). Capture its successful start synchronously while the
   // explicit modal mount calls the read. Clear the old reader aliases too.
   const capture=this.settingsReadCapture;
   if(capture){capture.started=true;if(capture.reader){this.nativeReader?.invalidateSelection();this.clearNativeReaderProjection();}}
   this.clearNativeTaskProjection();this.stopNativeTaskPoll();return complete;
  });
  this.menuDispatcher=new WorkbenchMenuDispatcher({
   'show-library':()=>{void this.switchMode('library')},'show-research':()=>{void this.switchMode('research')},
   'toggle-inspector':()=>{this.inspectorVisible=!this.inspectorVisible;this.shell.dataset.inspector=String(this.inspectorVisible)},
   'agent-settings':()=>this.openSettings()
  },this.nativeMenu,host==='native-read',()=>!!this.releaseSettingsClear&&this.backend.canReadAgentSettings());
  const header=el('header','browser-header');const mark=el('div','browser-mark');mark.append(this.glyph('app-mark'));header.append(mark,this.menuBar);this.menuBar.setAttribute('role','menubar');
  this.status.setAttribute('role','status');this.status.hidden=true;
  const surface=el('div','browser-surface');surface.append(this.content);this.tree.addEventListener('scroll',()=>this.closeRowTooltip(),{passive:true});this.sidebar.append(this.tree);const body=el('div','browser-workbench-body');const splitter=el('div','browser-sidebar-splitter');splitter.setAttribute('role','separator');splitter.setAttribute('aria-orientation','vertical');splitter.setAttribute('aria-label','侧栏宽度');splitter.tabIndex=0;
  this.installSplitter(splitter,body);body.append(this.nav,this.sidebar,splitter,surface);
  const bell=button('',()=>{},'browser-notification');bell.onclick=event=>{if(this.nativeNotifyGesture(event))this.toggleNotifications()};bell.setAttribute('aria-label',this.locale==='en-US'?'Notifications':'通知');bell.setAttribute('aria-expanded','false');this.notificationButton=bell;this.statusFooter.append(el('span','spacer'),this.status,bell);this.updateNotification();this.shell.append(header,body,this.statusFooter);root.replaceChildren(this.shell);this.renderNav();this.renderMenu();
  document.addEventListener('pointerdown',event=>{if(this.notificationState?.open&&!this.notificationPopover?.contains(event.target as Node)&&!this.notificationButton?.contains(event.target as Node)&&this.nativeNotifyGesture(event))this.closeNotifications();if(this.openMenu!==undefined&&!this.menuBar.contains(event.target as Node)){this.openMenu=undefined;this.renderMenu()}},{signal:this.lifecycle.signal});
  document.addEventListener('keydown',event=>{if(event.key==='Escape'&&this.notificationState?.open&&this.nativeNotifyGesture(event)){event.preventDefault();this.closeNotifications();this.notificationButton?.focus();return}if(event.key==='Escape'&&this.openMenu!==undefined){event.preventDefault();const index=this.openMenu;this.openMenu=undefined;this.renderMenu();this.menuBar.querySelectorAll<HTMLButtonElement>('.menu-trigger')[index]?.focus()}},{signal:this.lifecycle.signal});
 }
 private glyph(name:string){const image=el('img','browser-glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 private renderMenu(){
  this.menuBar.replaceChildren();const view=this.menuDispatcher.present(this.locale,this.mode);
  view.sections.forEach((menu,index)=>{
   const drop=el('div','dropdown');const trigger=button(menu.label,()=>{},'ghost menu-trigger');
   trigger.onclick=event=>{this.openMenu=this.openMenu===index?undefined:index;if(this.openMenu!==undefined){this.nativeMenu?.request();if(this.mode==='research'&&this.chatPage)this.renderResearchTree();if(event.isTrusted&&menu.groups.some(group=>group.some(row=>row.action==='agent-settings')))this.refreshNativeSettingsCapability();}this.renderMenu()};
   trigger.setAttribute('aria-haspopup','menu');trigger.setAttribute('aria-expanded',String(this.openMenu===index));trigger.setAttribute('role','menuitem');drop.append(trigger);
   if(this.openMenu===index){const popup=el('div','popup');popup.setAttribute('role','menu');
    // Preserve the existing menu DOM and styles. Native logical groups
    // define order only; no additional visual containers are introduced.
    for(const entry of menu.groups.flat()){const item=button(entry.label,()=>{},'ghost');
     item.onclick=event=>{
      // The trusted packaged renderer requires actual user click/keyboard
      // activation for a native action. COM source checks independently
      // prove the physical top document, not a cryptographic OS gesture.
      if(this.nativeMenu&&entry.action!=='show-library'&&entry.action!=='show-research'&&entry.action!=='toggle-inspector'&&!event.isTrusted)return;
      this.openMenu=undefined;
      if(this.host==='native-read'&&entry.action==='agent-settings'){
       if(event.isTrusted){
        if(this.menuDispatcher.consumeNativeSettingsRead(view))this.openSettings(event);
        else this.menuDispatcher.dispatch(view,entry.action); // no actual read capability: original real native editor
       }
      }else this.menuDispatcher.dispatch(view,entry.action);
      this.renderMenu();
     };
     item.setAttribute('role','menuitem');item.disabled=!entry.enabled;popup.append(item)}
    popup.onkeydown=e=>{if(e.key!=='ArrowDown'&&e.key!=='ArrowUp')return;e.preventDefault();const options=[...popup.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];const current=options.indexOf(document.activeElement as HTMLButtonElement);if(options.length)options[(current+(e.key==='ArrowDown'?1:options.length-1))%options.length]?.focus()};
    drop.append(popup);
   }this.menuBar.append(drop);
  });
 }
 private refreshNativeSettingsCapability(){
  // Only a subsequent explicit actual Tools menu open can re-check a
  // retired settings capability. Never reopen a modal or poll implicitly.
  if(this.host!=='native-read'||!this.releaseSettingsClear||this.disposed||this.busy||!this.settingsNeedsCapability||this.settingsCapabilityRefresh)return;
  if(this.backend.canReadAgentSettings()){this.settingsNeedsCapability=false;return;}
  const refresh=new AbortController();this.settingsCapabilityRefresh=refresh;
  void this.backend.capabilities(AbortSignal.any([refresh.signal,this.lifecycle.signal])).then(()=>{
   if(!this.disposed&&this.settingsCapabilityRefresh===refresh&&!refresh.signal.aborted){
    this.settingsNeedsCapability=false;if(this.openMenu!==undefined)this.renderMenu();
   }
  }).catch(()=>{/* no automatic retry; actual native menu remains available */}).finally(()=>{
   if(this.settingsCapabilityRefresh===refresh)this.settingsCapabilityRefresh=undefined;
  });
 }
 private retireNativeSettings(){
  this.settingsSurfaceWitness={};this.settingsReadCapture=undefined;
  this.backend.retireAgentSettingsRead();this.settingsNeedsCapability=true;
  this.settingsCapabilityRefresh?.abort();this.settingsCapabilityRefresh=undefined;
  const current=this.nativeSettings;if(current)this.closeSettingsPresentation(current.dialog);
 }
 private captureSettingsReadRestore():SettingsReadRestore{
  const restore:SettingsReadRestore={surface:this.settingsSurfaceWitness,started:false};
  if(this.busy||this.disposed||this.nativeTask?.pending())return restore;
  const taskEpoch=this.nativeTask?.epoch(),selection=this.selectedNativeTask(),taskView=this.taskView();
  if(taskEpoch!==undefined&&selection&&taskView)restore.task={epoch:taskEpoch,selection,view:taskView};
  const readerEpoch=this.nativeReader?.epoch(),state=this.librarySnapshot,readerView=this.libraryView;
  if(this.mode==='library'&&readerEpoch!==undefined&&readerView&&state?.nativeReader&&state.detail){
   const selected=state.items.find(row=>row.id===state.selectedItemId&&row.id===state.detail?.summary.id&&row.revision===state.detail?.summary.revision&&row.title===state.detail?.summary.title);
   if(selected)restore.reader={epoch:readerEpoch,row:selected,view:readerView,resultRoot:this.resultRoot,depth:this.libraryPageDepth};
  }
  return restore;
 }
 private restoreAfterSettingsRead(restore:SettingsReadRestore){
  // Ordinary local close only. Never run an old view's read after a real
  // native conceal, editor handoff, root/actor/view change or pending job.
  // The existing refresh paths are read-only and get no trusted selection
  // permit, automatic native navigation, launch or attachment open.
  if(!restore.started||restore.surface!==this.settingsSurfaceWitness||this.disposed||this.busy||
    this.settingsDialog||document.hidden||this.nativeTask?.pending())return;
  const task=restore.task;
  if(task&&this.nativeTask?.epoch()===task.epoch&&this.taskView()===task.view&&
    JSON.stringify(this.selectedNativeTask())===JSON.stringify(task.selection)){
   this.taskRefreshPending=true;this.refreshNativeTask();return;
  }
  const reader=restore.reader,state=this.librarySnapshot;
  if(reader&&this.mode==='library'&&this.nativeReader?.epoch()===reader.epoch&&this.libraryView===reader.view&&
    this.resultRoot===reader.resultRoot&&this.libraryPageDepth===reader.depth&&state?.selectedItemId===reader.row.id&&
    state.detail?.summary.id===reader.row.id&&state.detail.summary.revision===reader.row.revision&&state.detail.summary.title===reader.row.title&&
    state.items.some(row=>row.id===reader.row.id&&row.revision===reader.row.revision&&row.title===reader.row.title)){
   this.readerRefreshEpoch=reader.epoch;this.refreshNativeReader();
  }
 }
 private closeSettingsPresentation(dialog:HTMLDialogElement,restore=false){
  const current=this.nativeSettings;
  if(current?.dialog===dialog){
   this.nativeSettings=undefined;current.editorRequested=false;current.owner.abort();current.dispose();
   // If the user closed during the GET, wait for its actual local read
   // completion/cancellation before the one safe same-scope re-read.
   if(restore)void current.ready.then(()=>this.restoreAfterSettingsRead(current.restore));
  }
  if(this.settingsDialog===dialog)this.settingsDialog=undefined;
  if(dialog.open)dialog.close();dialog.remove();
  if(restore)queueMicrotask(()=>{this.refreshNativeChatCatalog();this.refreshNativeChatCapability()});
 }
 private updateNativeSettingsEditor(){
  const current=this.nativeSettings;if(!current||!current.dialog.open)return;
  const available=this.nativeMenu?.capability()?.actions.includes('agent-settings')===true;
  if(!available&&!current.editorRequested){current.editor?.remove();current.editor=undefined;return;}
  if(!current.editor&&available){
   const edit=button(this.locale==='en-US'?'Edit settings':'编辑配置',()=>{},'ghost');
   edit.onclick=event=>{
    if(!event.isTrusted||this.nativeSettings!==current||!current.dialog.open||!current.settled||current.editorRequested||
      !this.nativeMenu?.capability()?.actions.includes('agent-settings'))return;
    // This is the owner's one explicit native edit request. Re-fetch the
    // actual current native menu capability before dispatching action19;
    // no per-profile command or approval is fabricated in the read view.
    current.editorRequested=true;this.updateNativeSettingsEditor();this.nativeMenu.request();
   };
   current.heading.insertBefore(edit,current.close);current.editor=edit;
  }
  if(current.editor)current.editor.disabled=!current.settled||current.editorRequested;
 }
 private onSettingsMenuCapability(){
  const current=this.nativeSettings;if(!current||!current.dialog.open)return;
  if(current.editorRequested){
   current.editorRequested=false;
   if(this.nativeMenu?.capability()?.actions.includes('agent-settings')){
    const view=this.menuDispatcher.present(this.locale,this.mode);
    // Consume the existing scoped native menu action only after the
    // canonical read projection and dialog have been actually retired.
    this.closeSettingsPresentation(current.dialog);
    this.menuDispatcher.dispatch(view,'agent-settings');
    this.renderMenu();return;
   }
   // A denied/cleared/timed out capability does not open anything, retry
   // or represent success. A real fresh capability may offer the edit later.
  }
  this.updateNativeSettingsEditor();
 }
 private openSettings(activation?:Event){
  if(this.settingsDialog?.open){this.settingsDialog.focus();return}
  const native=this.host==='native-read';
  if(native&&(!this.releaseSettingsClear||!activation?.isTrusted||!this.backend.canReadAgentSettings()))return;
  const dialog=el('dialog','browser-settings-dialog');dialog.setAttribute('aria-label','Agent 配置');
  const heading=el('div','browser-settings-title');heading.append(el('span','','Agent 配置'),el('span','spacer'));
  const close=button('',()=>dialog.close(),'browser-settings-close');close.setAttribute('aria-label','关闭');close.append(this.glyph('close'));heading.append(close);
  const mount=el('div','browser-settings-mount');dialog.append(heading,mount);this.shell.append(dialog);this.settingsDialog=dialog;
  if(native){
   // The same approved modal/layout now receives actual device-global
   // read data, never owner-write capability. No alternate UI.
   mount.setAttribute('data-litshop-native-settings-owner','');
   const owner=new AbortController();
   dialog.addEventListener('close',()=>this.closeSettingsPresentation(dialog,true),{once:true});
   dialog.showModal();
   const restore=this.captureSettingsReadRestore();this.settingsReadCapture=restore;
   let mounted:ReturnType<typeof mountNativeAgentSettingsFromReadHost>;
   try{mounted=mountNativeAgentSettingsFromReadHost(dialog,mount,this.backend,activation!,AbortSignal.any([owner.signal,this.lifecycle.signal]));}
   catch{owner.abort();this.closeSettingsPresentation(dialog);return;}
   finally{if(this.settingsReadCapture===restore)this.settingsReadCapture=undefined;}
   if(!mounted){owner.abort();this.closeSettingsPresentation(dialog);return;}
   const current:NativeSettingsModal={dialog,heading,close,owner,dispose:mounted.dispose,ready:mounted.ready,restore,settled:false,editorRequested:false};
   this.nativeSettings=current;this.updateNativeSettingsEditor();
   void mounted.ready.then(()=>{if(this.nativeSettings===current&&dialog.open){current.settled=true;this.updateNativeSettingsEditor();}});
   return;
  }
  // Ordinary preview retains its existing unavailable presentation. It
  // never reads device settings or receives a native owner capability.
  const settings=new AgentSettingsView(mount);settings.clear();
  dialog.addEventListener('close',()=>{settings.dispose();this.closeSettingsPresentation(dialog)},{once:true});
  dialog.showModal();
 }
 private renderNav(){
  this.shell.dataset.mode=this.mode??'library';this.nav.replaceChildren();this.nav.setAttribute('aria-label','工作台');
  for(const [mode,label] of [['library',this.locale==='en-US'?'Library':'文献'],['research',this.locale==='en-US'?'Research':'研究']] as const){
   const b=button('',()=>void this.switchMode(mode),'browser-nav-item');b.append(this.glyph(mode));b.title=label;b.setAttribute('aria-label',label);b.classList.toggle('active',mode===this.mode);b.setAttribute('aria-current',mode===this.mode?'page':'false');this.nav.append(b);
  }
 }
 private current(controller:AbortController){return !this.disposed&&this.active===controller&&!controller.signal.aborted}
 private showError(category:ReturnType<typeof previewErrorCategory>,source:Mode|'workbench'){
  // Native errors are recorded by the actual native owner/Notify, never as
  // a second browser inbox. The explicit development preview remains unchanged.
  if(this.host==='browser-preview')this.notifications.record(category,source,Date.now());
  this.renderTransient();this.updateNotification();
 }
 private resetError(){if(this.host==='browser-preview')this.notifications.dismissTransient();this.renderTransient()}
 private renderTransient(){
  window.clearTimeout(this.notificationTimer);
  const entry=this.host==='native-read'?this.nativeNotifications?.transient():this.notifications.transient(Date.now());this.status.hidden=!entry;
  this.status.textContent=entry?notificationText(entry,this.locale):'';
  if(entry){
   this.status.dataset.severity=entry.severity;
   // Native transient expiry is an observed owner snapshot, not a guessed JS timer.
   if(this.host==='browser-preview')this.notificationTimer=window.setTimeout(()=>this.renderTransient(),entry.severity==='error'?20_000:8_000);
  }
 }
 private updateNotification(){
  const bell=this.notificationButton;if(!bell)return;
  const n=this.notificationState;
  if(this.host==='native-read'){
   const available=this.nativeNotifications?.available===true;
   bell.disabled=!available;
   bell.setAttribute('aria-busy',String(this.nativeNotifications?.pending===true));
   if(!available){
    bell.dataset.notificationAvailability='unavailable';delete bell.dataset.severity;
    bell.title=this.locale==='en-US'?'Native notifications unavailable':'原生通知暂不可用';
    bell.setAttribute('aria-label',bell.title);bell.setAttribute('aria-expanded','false');
    this.notificationPopover?.remove();this.notificationPopover=undefined;
    if(bell.dataset.icon!=='bell'){bell.dataset.icon='bell';bell.replaceChildren(this.glyph('bell'))}
    return;
   }
   delete bell.dataset.notificationAvailability;bell.removeAttribute('title');bell.setAttribute('aria-label',this.locale==='en-US'?'Notifications':'通知');
  }
  if(!n)return;
  bell.dataset.severity=n.badge??'normal';bell.setAttribute('aria-expanded',String(n.open));
  const icon=n.muted?'bell-off':'bell';if(bell.dataset.icon!==icon){bell.dataset.icon=icon;bell.replaceChildren(this.glyph(icon))}
  if(n.open)this.renderNotificationHistory();
  else if(this.host==='native-read'){this.notificationPopover?.remove();this.notificationPopover=undefined}
 }
 private nativeNotifyGesture(event:Event){return this.physicalNotifications===undefined||event.isTrusted}
 private closeNotifications(){
  if(this.host==='native-read'){if(this.nativeNotifications?.open)void this.nativeNotifications.command({kind:'toggle'});return}
  this.notifications.hide();this.notificationPopover?.remove();this.notificationPopover=undefined;this.updateNotification();
 }
 private toggleNotifications(){
  if(this.host==='native-read'){void this.nativeNotifications?.command({kind:'toggle'});return}
  if(this.notifications.open){this.closeNotifications();return}
  this.notifications.show();this.renderTransient();this.updateNotification();
 }
 private renderNotificationHistory(){
  const n=this.notificationState;if(!n)return;
  const isEn=this.locale==='en-US';const t=(zh:string,en:string)=>isEn?en:zh,pending=this.host==='native-read'&&this.nativeNotifications?.pending===true;
  let pop=this.notificationPopover;
  if(!pop){pop=el('div','browser-notification-history');pop.setAttribute('role','region');pop.setAttribute('aria-label',t('通知记录','Notification history'));this.statusFooter.append(pop);this.notificationPopover=pop}
  const before=pop.querySelector('.browser-notification-list')?.scrollTop??0;
  // Capture only current focus inside this popup. A newly arrived error
  // must not pull keyboard focus away from the research/library surface.
  let focused:NotificationFocus|undefined;
  const active=document.activeElement;
  if(active instanceof HTMLButtonElement&&pop.contains(active)){
   const action=active.dataset.notificationAction;
   if(action==='mute'||action==='clear'||action==='close')focused={action};
   else if(action==='remove'){
    const index=Array.from(pop.querySelectorAll('[data-notification-action="remove"]')).indexOf(active),id=this.host==='native-read'?active.dataset.notificationRow:Number(active.dataset.notificationRow);
    if(index>=0&&id!==undefined&&n.history.some(entry=>entry.id===id))focused={action,id,index};
   }
  }
  const header=el('div','browser-notification-header');header.append(this.glyph('bell'),el('span','browser-notification-title',t('通知','Notifications')+' ('+n.history.length+')'));
  const action=(kind:NotificationFocus['action'],glyph:string,label:string,doIt:()=>void)=>{const b=button('',()=>{},'browser-notification-action');b.onclick=event=>{if(this.nativeNotifyGesture(event))doIt()};b.dataset.notificationAction=kind;b.title=label;b.setAttribute('aria-label',label);b.append(this.glyph(glyph));return b};
  const mute=action('mute','bell-off',n.muted?t('恢复通知','Unmute notifications'):t('不通知','Mute notifications'),()=>{
   if(this.host==='native-read'){void this.nativeNotifications?.command({kind:'mute'});return}
   this.notifications.toggleMuted();this.renderTransient();this.updateNotification()
  });mute.setAttribute('aria-pressed',String(n.muted));if(pending)mute.setAttribute('aria-disabled','true');
  const clear=action('clear','trash',t('清除全部通知','Clear all notifications'),()=>{
   if(this.host==='native-read'){void this.nativeNotifications?.command({kind:'clear'});return}
   this.notifications.clear();this.renderTransient();this.updateNotification()
  });clear.disabled=n.history.length===0;if(pending)clear.setAttribute('aria-disabled','true');
  const close=action('close','close',t('关闭通知记录','Close notification history'),()=>{this.closeNotifications();this.notificationButton?.focus()});if(pending)close.setAttribute('aria-disabled','true');
  header.append(mute,clear,close);
  const list=el('div','browser-notification-list');
  if(!n.history.length)list.append(el('span','browser-notification-empty',t('暂无通知','No notifications')));
  for(const entry of n.history){
   const row=el('div','browser-notification-row'),dot=el('span','browser-notification-severity');dot.dataset.severity=entry.severity;dot.setAttribute('aria-hidden','true');
   const details=el('div','browser-notification-details'),meta=el('div','browser-notification-meta');
   const date=entry.time===null?'—':new Date(entry.time).toLocaleString(this.locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
   meta.append(el('span','',notificationSource(entry.source,this.locale)),el('time','',date));
   details.append(el('div','browser-notification-message',notificationText(entry,this.locale)),meta);
   const remove=action('remove','close',t('移除此条通知','Remove notification'),()=>{
    if(this.host==='native-read'){if(typeof entry.id==='string')void this.nativeNotifications?.command({kind:'remove',id:entry.id});return}
    if(typeof entry.id==='number')this.notifications.remove(entry.id);this.updateNotification()
   });if(pending)remove.setAttribute('aria-disabled','true');remove.dataset.notificationRow=String(entry.id);row.append(dot,details,remove);list.append(row);
  }
  pop.replaceChildren(header,list);list.scrollTop=before;
  const restore=notificationFocusAfterUpdate(focused,n.history.map(entry=>entry.id));
  if(restore){
   // Action keys and entry IDs were minted by the inbox itself (not text),
   // so translation, arrival order and repeated labels cannot retarget Enter.
   const selector=restore.action==='remove'?`[data-notification-action="remove"][data-notification-row="${restore.id}"]`:`[data-notification-action="${restore.action}"]`;
   const button=pop.querySelector<HTMLButtonElement>(selector);
   if(button&&!button.disabled)button.focus({preventScroll:true});
  }
 }
 private installSplitter(splitter:HTMLElement,body:HTMLElement){
  const setWidth=(width:number)=>{this.sidebarWidth=Math.max(144,Math.min(420,body.clientWidth>0?Math.max(144,body.clientWidth-320):420,Math.round(width)));this.shell.style.setProperty('--browser-sidebar-width',this.sidebarWidth+'px');splitter.setAttribute('aria-valuenow',String(this.sidebarCollapsed?0:this.sidebarWidth))};
  const toggle=()=>{this.sidebarCollapsed=!this.sidebarCollapsed;this.shell.dataset.sidebarCollapsed=String(this.sidebarCollapsed);this.sidebar.hidden=this.sidebarCollapsed;restore.setAttribute('aria-label',this.sidebarCollapsed?'展开侧栏':'折叠侧栏');restore.replaceChildren(this.glyph(this.sidebarCollapsed?'chevron-right':'chevron-down'));setWidth(this.sidebarWidth)};
  const restore=button('',toggle,'browser-sidebar-fold');restore.setAttribute('aria-label','折叠侧栏');restore.append(this.glyph('chevron-down'));splitter.append(restore);splitter.setAttribute('aria-valuemin','0');splitter.setAttribute('aria-valuemax','420');setWidth(this.sidebarWidth);
  splitter.onkeydown=e=>{if(e.target!==splitter)return;if(e.key==='Enter'){toggle();e.preventDefault()}else if(e.key==='ArrowLeft'||e.key==='ArrowRight'){if(this.sidebarCollapsed)toggle();setWidth(this.sidebarWidth+(e.key==='ArrowLeft'?-16:16));e.preventDefault()}};
  let drag:{id:number;x:number;width:number}|undefined;
  splitter.onpointerdown=e=>{if(e.target!==splitter||e.button!==0)return;if(this.sidebarCollapsed)toggle();drag={id:e.pointerId,x:e.clientX,width:this.sidebarWidth};splitter.setPointerCapture(e.pointerId);e.preventDefault()};
  splitter.onpointermove=e=>{if(drag?.id===e.pointerId)setWidth(drag.width+e.clientX-drag.x)};
  const end=(e:PointerEvent)=>{if(drag?.id===e.pointerId)drag=undefined};splitter.onpointerup=end;splitter.onpointercancel=end;splitter.onlostpointercapture=end;
 }
 private savedSelection():PreviewSelection|undefined{
  if(this.host!=='browser-preview'||this.disposed)return;
  try{const raw=sessionStorage.getItem(BrowserWorkbench.selectionKey);return raw?parsePreviewSelection(JSON.parse(raw)):undefined}catch{return undefined}
 }
 private rememberSelection(){
  if(this.host!=='browser-preview'||this.disposed)return;
  try{
   const actual=this.mode==='research'?(this.chatHistory?{mode:'research' as const,chatId:this.chatHistory.summary.id}:{mode:'research' as const,projectId:this.project?.id,taskId:!this.coordinatorSelected&&this.researchSnapshot?.taskId!==this.project?.id?this.researchSnapshot?.taskId:undefined,coordinatorId:this.coordinatorSelected?this.coordinatorSnapshot?.main?.conversationId:undefined}):{mode:'library' as const,itemId:this.librarySnapshot?.detail?.summary.id,...(this.resultRoot?{sealedResults:true}:{})};
   const value=parsePreviewSelection(actual);if(value)sessionStorage.setItem(BrowserWorkbench.selectionKey,JSON.stringify(value));else sessionStorage.removeItem(BrowserWorkbench.selectionKey);
  }catch{/* storage unavailable: no persistent fallback */}
 }
 async start(){
  if(this.started||this.disposed)return;
  this.started=true;
  if(this.nativeNotifications)void this.nativeNotifications.start();
  const restore=this.savedSelection();await this.switchMode(restore?.mode??'library',restore);
  if(this.host==='browser-preview'&&!this.disposed)this.pollAssets();
 }
 /** Native owner retirement releases all view activity, not just its DOM.
  * The host independently revokes the corresponding read/IPC scope. */
 dispose(){
  if(this.disposed)return;
  this.disposed=true;this.releaseSettingsClear?.();this.releaseSettingsClear=undefined;this.retireNativeSettings();this.nativeMenu?.dispose();this.nativeReader?.dispose();this.nativeTask?.dispose();this.releaseTaskReadFence?.();this.stopNativeTaskPoll();this.readerRefreshEpoch=undefined;this.researchView?.detachNativeTaskPort();this.chatView?.detachNativeTaskPort();this.nativeNotifications?.dispose();this.physicalNotifications?.dispose();this.lifecycle.abort();this.active?.abort();this.stopBoardPoll();
  this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.researchView?.applyHostMessage({version:1,type:'research.clear'});
  this.libraryView?.applyHostMessage({version:1,type:'library.clear'});
  window.clearTimeout(this.assetTimer);window.clearTimeout(this.notificationTimer);
  if(this.settingsDialog)this.closeSettingsPresentation(this.settingsDialog);this.closeRowTooltip();
  this.shell.remove();
 }
 private async reloadStyles(revision:string):Promise<boolean>{
  const links=[...document.querySelectorAll<HTMLLinkElement>('link[rel=stylesheet]')];
  const pending:{old:HTMLLinkElement;next:HTMLLinkElement;media:string;loaded:Promise<boolean>}[]=[];
  for(const old of links){const url=refreshedStylesheet(old.href,document.baseURI,revision);if(!url)continue;
   const next=old.cloneNode(false) as HTMLLinkElement;const media=old.media;next.media='not all';next.href=url;
   const loaded=new Promise<boolean>(resolve=>{const timeout=setTimeout(()=>resolve(false),8000);next.onload=()=>{clearTimeout(timeout);resolve(true)};next.onerror=()=>{clearTimeout(timeout);resolve(false)}});
   old.after(next);pending.push({old,next,media,loaded});
  }
  if(!pending.length)return false;
  const results=await Promise.all(pending.map(p=>p.loaded));
  if(results.some(ok=>!ok)){for(const {next} of pending)next.remove();return false}
  // Apply the complete CSS snapshot in one turn. DOM, selection, scroll,
  // draft text and all real daemon scopes stay intact.
  for(const {old,next,media} of pending){next.media=media;old.remove()}
  return true;
 }
 private pollAssets(){
  if(this.reloading||this.disposed||this.host!=='browser-preview')return;
  this.assetTimer=window.setTimeout(async()=>{
   this.assetTimer=undefined;
   try{
    if(!document.hidden&&!this.busy&&this.caps){
     const version=await this.backend.assetsVersion();if(this.disposed||document.hidden||this.busy)return;const prior=this.assetVersion;
     if(!prior)this.assetVersion=version;
     else if(prior.jsRevision!==version.jsRevision){this.rememberSelection();this.reloading=true;window.location.reload();return}
     else if(prior.cssRevision!==version.cssRevision){if(await this.reloadStyles(version.cssRevision))this.assetVersion=version}
    }
   }catch{/* Watch endpoint optional; existing real backend stays connected. */}
   finally{if(!this.reloading)this.pollAssets()}
  },1500);
 }
 private async work(operation:(signal:AbortSignal,controller:AbortController)=>Promise<void>){
  if(this.disposed||this.nativeTask?.pending())return;
  // Never interrupt the physically admitted selection/action with another
  // poll/read; the transport settles or expires within ten seconds.
  // Every new read/view operation can retire the physical selected-row
  // receipt. Remove its choices before starting a different scope.
  this.nativeReader?.invalidateSelection();this.clearNativeReaderProjection();
  this.active?.abort();const c=new AbortController(),source=this.mode??'workbench';this.active=c;this.busy=true;this.resetError();
  try{await operation(c.signal,c)}catch(error){if(this.current(c)){const category=previewErrorCategory(error);console.warn('[litshop-preview]',category);this.showError(category,source)}}finally{if(this.current(c)){this.busy=false;this.refreshNativeChatCatalog();this.refreshNativeReader();this.refreshNativeTask();this.refreshNativeChatCapability()}}
 }
 async switchMode(mode:Mode,restore?:PreviewSelection){
  if(this.disposed||this.nativeTask?.pending())return;
  this.taskRefreshPending=false;this.nativeChatCapabilityWanted=false;this.nativeChatCatalogRefreshPending=false;this.nativeChatCreateAnchor=undefined;this.stopNativeTaskPoll();this.researchView?.detachNativeTaskPort();this.chatView?.detachNativeTaskPort();
  const previous=this.mode;
  if(previous&&previous!==mode&&this.settingsDialog)this.closeSettingsPresentation(this.settingsDialog);
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.mode=mode;this.openMenu=undefined;this.renderMenu();this.expanded=true;this.renderNav();this.tree.replaceChildren();this.content.replaceChildren();
  this.librarySnapshot=undefined;this.project=undefined;this.projectSnapshot=undefined;this.coordinatorSnapshot=undefined;this.coordinatorSelected=false;this.researchSnapshot=undefined;this.handoffHistory=undefined;this.libraryPage=undefined;this.libraryPageDepth=0;this.libraryResults=undefined;this.resultRoot=false;this.projectPage=undefined;this.projectPageDepth=0;this.projectPageRefreshNeeded=false;this.chatPage=undefined;this.chatHistory=undefined;this.chatView=undefined;
  this.libraryView=mode==='library'?new LibraryView(this.content,{send:intent=>this.onLibraryIntent(intent)}):undefined;
  this.researchView=mode==='research'?new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)},undefined,undefined,undefined,q=>this.navigateHandoff(q),q=>this.detailHandoff(q)):undefined;
  if(this.nativeTask)this.researchView?.attachNativeTaskPort(this.nativeTask);
  await this.work(async(signal,c)=>{
   if(previous&&previous!==mode)await this.backend.clear(previous,signal);
   const caps=await this.backend.capabilities(signal);if(!this.current(c))return;this.caps=caps;
   if(mode==='library'){
    this.renderLibraryNavigation();
    if(restore?.mode==='library'&&restore.sealedResults&&caps.sealedResearchResultList){await this.loadResultPage(undefined,signal,c,restore.itemId);return}
    const page=await this.backend.library(signal);if(!this.current(c))return;this.libraryPage=page;this.publishLibrary();
    const item=restore?.mode==='library'&&restore.itemId?page.items.find(x=>x.id===restore.itemId):page.items[0];
    if(item)await this.fetchLibraryItem(item,signal,c);
   }else{
    const page=await this.backend.projects(signal);if(!this.current(c))return;this.projectPage=page;
    if(caps.independentChatRead){this.chatPage=await this.backend.independentChats(undefined,signal);if(!this.current(c))return;this.nativeChatCapabilityWanted=this.host==='native-read';}
    this.renderResearchTree();
    const restoredChat=restore?.mode==='research'&&restore.chatId?this.chatPage?.chats.find(r=>r.id===restore.chatId):undefined;
    if(restoredChat){await this.loadIndependentChat(restoredChat,signal,c);return;}
    const selected=restore?.mode==='research'&&restore.projectId&&caps.researchProgress?page.projects.find(p=>p.id===restore.projectId):undefined;
    if(selected){const scoped=await this.backend.selectProject(selected,signal);if(!this.current(c))return;
     this.project=selected;this.projectSnapshot=scoped;await this.loadCoordinator(selected,scoped,signal);if(!this.current(c))return;this.publishResearch(scoped);
     if(restore?.mode==='research'&&restore.coordinatorId&&this.coordinatorSnapshot?.main?.conversationId===restore.coordinatorId){const history=await this.loadCoordinatorHistory(selected,scoped,signal);if(!this.current(c))return;this.activateCoordinator(selected,restore.coordinatorId,history);await this.loadCoordinatorHandoffs(signal,c)}
     else if(restore?.mode==='research'&&restore.taskId&&scoped.progress?.canSelectTask&&scoped.progress.tasks?.some(t=>t.id===restore.taskId)){
      const task=await this.backend.selectTask(selected,scoped,restore.taskId,signal);if(!this.current(c))return;this.publishResearch(task);await this.loadTaskHistory(selected,task,signal,c);
     }
    }else this.rememberSelection();
   }
  });
 }
 private publishLibrary(detail?:LibrarySnapshot['detail'],locale:LibrarySnapshot['locale']=this.locale,nativeReader?:LibrarySnapshot['nativeReader']){
  if(!this.libraryPage||!this.libraryView)return;
  if(this.locale!==locale){this.locale=locale;document.documentElement.lang=locale;this.renderNav();this.renderMenu()}
  if(this.resultRoot&&detail&&!detail.researchResult)throw Error('Selected result no longer sealed');
  const snapshot:LibrarySnapshot={viewRevision:++this.revision,locale,mode:'list_detail',items:this.libraryPage.items,selectedItemId:detail?.summary.id,detail,canSelect:true,canSearch:false,hasMore:this.resultRoot?!!this.libraryResults?.nextToken:!!this.caps?.libraryPagination&&!!this.libraryPage.nextToken,canReviewMetadata:false,...(this.resultRoot?{resultListing:true}:{}),...(nativeReader?{nativeReader}:{})};
  if(!this.libraryView.applyHostMessage({version:1,type:'library.snapshot',snapshot}))throw new Error('Invalid library projection');this.librarySnapshot=snapshot;this.rememberSelection();this.renderLibraryNavigation();
 }
 private clearNativeReaderProjection(){
  const state=this.librarySnapshot;
  if(state?.nativeReader&&this.mode==='library')this.publishLibrary(state.detail,state.locale);
 }
 private selectedNativeTask():NativeTaskSelection|undefined{
  if(this.mode!=='research'||this.researchBoard)return undefined;
  const chat=this.chatHistory?.summary;if(chat)return decodeNativeTaskSelection({kind:'independent',chatId:chat.id,catalogRevision:chat.revision});
  const c=this.coordinatorSelected?this.coordinatorSnapshot:undefined,m=c?.main;
  if(c&&m)return decodeNativeTaskSelection({kind:'coordinator',projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,conversationId:m.conversationId,mainRevision:m.revision});
  const s=this.researchSnapshot,p=s?.progress;
  return s&&p?.selection==='task'?decodeNativeTaskSelection({kind:'task',projectId:s.projectId,generation:p.projectGeneration,viewRevision:s.revision,taskId:s.taskId,taskRevision:p.taskRevision}):undefined
 }
 private taskView(){return this.chatHistory?this.chatView:this.researchView}
 private clearNativeTaskProjection(){this.researchView?.clearNativeTaskSnapshot();this.chatView?.clearNativeTaskSnapshot()}
 private stopNativeTaskPoll(){if(this.taskPollTimer!==undefined)window.clearTimeout(this.taskPollTimer);this.taskPollTimer=undefined}
 private scheduleNativeTaskPoll(){
  this.stopNativeTaskPoll();
  if(!this.selectedNativeTask()||this.disposed)return;
  this.taskPollTimer=window.setTimeout(()=>{this.taskPollTimer=undefined;this.taskRefreshPending=true;this.refreshNativeTask()},2000);
 }
 private nativeTaskEdge(edge:NativeTaskTransportEdge,snapshot?:NativeTaskSnapshot){
  if(this.disposed)return;
  if(edge==='snapshot'&&snapshot){
   const selection=this.selectedNativeTask();
   if(JSON.stringify(selection)!==JSON.stringify(snapshot.selection))return;
   if(this.taskView()?.applyNativeTaskSnapshot(snapshot)){
    this.stopNativeTaskPoll();if(snapshot.projection.canStop)this.scheduleNativeTaskPoll();
   }
   return
  }
  if(edge==='withdraw'){
   // Pending selection already has no rights. Do not invalidate its
   // controller binding during actual physical admission.
   if(!this.nativeTask?.pending())this.clearNativeTaskProjection();
   this.stopNativeTaskPoll();return
  }
  if(edge==='ready'||edge==='clear'){
   this.clearNativeTaskProjection();this.stopNativeTaskPoll();
   this.taskRefreshPending=edge==='ready';
   this.projectPageRefreshNeeded=edge==='ready'&&!!this.caps?.researchPagination;
   this.nativeChatCapabilityWanted=edge==='ready'&&this.mode==='research'&&!!this.caps?.independentChatRead;
  }else if(edge==='refresh')this.taskRefreshPending=true;
  this.refreshNativeChatCatalog();this.refreshNativeTask();this.refreshNativeChatCapability()
 }
 /** Refresh only the displayed actual actor's read-only history. No
  * selection permit, agent start, retry or automatic owner prompt. */
 private refreshNativeTask(){
  if(!this.taskRefreshPending||this.disposed||this.busy||this.nativeTask?.pending()||this.nativeTask?.epoch()===undefined||document.hidden||this.nativeChatCreateAnchor!==undefined&&this.nativeChatCreateAnchor===this.active)return;
  this.taskRefreshPending=false;const selected=this.selectedNativeTask();if(!selected)return;
  if(selected.kind==='independent'){void this.refreshChat();return}
  const project=this.project;if(!project||project.id!==selected.projectId||project.generation!==selected.generation)return;
  if(this.caps?.researchPagination&&this.projectPageRefreshNeeded){
   this.projectPageRefreshNeeded=false;const depth=this.projectPageDepth,epoch=this.nativeTask?.epoch();
   // A new physical scope cannot reuse the previous index token/row. Reissue
   // fresh pages to the prior ordinal and require the exact previous project.
   void this.work(async(signal,c)=>{
    const fresh=await reissueIndexPage(depth,()=>this.backend.projects(signal),t=>this.backend.projectsPage(t,signal),()=>this.current(c)&&epoch===this.nativeTask?.epoch());
    if(!this.current(c)||epoch!==this.nativeTask?.epoch())return;this.projectPage=fresh.page;this.projectPageDepth=fresh.depth;
    const row=fresh.depth===depth&&fresh.page.projects.find(p=>p.id===project.id&&p.generation===project.generation&&p.name===project.name);
    if(!row){this.clearProjectSelection();this.renderResearchTree();this.rememberSelection();return}
    this.project=row;this.renderResearchTree();
    // A separate read-only pass reopens the exact same logical actor; it
    // has no captureSelection permit and cannot issue native navigation.
    this.taskRefreshPending=true;
   });return;
  }
  if(selected.kind==='coordinator')void this.selectCoordinator(project,false);
  else void this.selectTask(project,selected.taskId,false)
 }
 /** AFTER final exact selected history/handoff read and actual offer. Only
  * the trusted original row gesture can arm this one explicit nav. */
 private async presentNativeTask(owner:AbortController,epoch:number|undefined,permit?:object){
  if(!this.current(owner)||!this.nativeTask)return;
  const selection=this.selectedNativeTask(),view=this.taskView();if(!selection||!view)return;
  const armed=await this.nativeTask.present(epoch,selection,permit);
  if(armed&&this.current(owner)&&view===this.taskView()){
   const ready=await view.selectNativeTask();
   if(ready&&this.current(owner)&&this.nativeTask?.running())this.scheduleNativeTaskPoll();
  }
 }
 private nativeReaderEdge(edge:'ready'|'clear'){
  if(this.disposed)return;
  this.clearNativeReaderProjection();
  this.readerRefreshEpoch=edge==='ready'?this.nativeReader?.epoch():undefined;
  this.refreshNativeReader();
 }
 private refreshNativeReader(){
  const epoch=this.readerRefreshEpoch;
  if(epoch===undefined||epoch!==this.nativeReader?.epoch()||this.busy||this.disposed)return;
  this.readerRefreshEpoch=undefined;
  // On actual resume the native read scope may have retired while the
  // canonical DOM was hidden. Reissue a read-only root page and reselect
  // only the same exact row if it still exists. Never use an old cursor,
  // select a replacement item/revision, or automatically open an attachment.
  const state=this.librarySnapshot;
  if(this.mode!=='library'||!state?.selectedItemId||!state.detail)return;
  const selected=state.items.find(row=>row.id===state.selectedItemId&&row.revision===state.detail?.summary.revision&&row.title===state.detail?.summary.title);
  if(!selected)return;
  void this.work(async(signal,c)=>{
   const depth=this.libraryPageDepth;
   const root=this.resultRoot;
   const fresh=!root&&this.caps?.libraryPagination?await reissueIndexPage(depth,()=>this.backend.library(signal),t=>this.backend.libraryPage(t,signal),()=>this.current(c)&&epoch===this.nativeReader?.epoch()):undefined;
   const page=fresh?.page??(root?await this.backend.sealedResults(undefined,signal):await this.backend.library(signal));
   if(!this.current(c)||epoch!==this.nativeReader?.epoch())return;
   if(root)this.libraryResults=page as SealedResultLibraryPage;
   this.libraryPageDepth=fresh?.depth??0;this.libraryPage=page;this.publishLibrary();
   const row=(!fresh||fresh.depth===depth)&&page.items.find(item=>item.id===selected.id&&item.revision===selected.revision&&item.title===selected.title);
   if(row)await this.fetchLibraryItem(row,signal,c);
  });
 }
 private renderLibraryNavigation(){
  this.tree.replaceChildren();const all=button(this.locale==='en-US'?'My Library':'我的文献',()=>void this.switchMode('library'),'browser-all-library');all.classList.toggle('selected',!this.resultRoot);this.tree.append(all);
  if(this.caps?.sealedResearchResultList){
   const caption=this.locale==='en-US'?'Research results':'研究成果',root=button('',()=>void this.openResultRoot(),'browser-all-library browser-results-root');root.append(this.glyph('research'),el('span','',caption));root.classList.toggle('selected',this.resultRoot);root.setAttribute('aria-current',this.resultRoot?'page':'false');this.tree.append(root);
   if(this.resultRoot&&this.libraryResults?.unverified){const count=el('small','browser-truncated',(this.locale==='en-US'?'Unverified candidates: ':'本页未核验成果：')+this.libraryResults.unverified);this.tree.append(count)}
  }
  if(!this.resultRoot&&this.libraryPage?.hasMore&&!this.libraryPage.nextToken){const note=el('small','browser-truncated','…');note.title='仅显示已加载文献';this.tree.append(note)}
 }
 private async openResultRoot(){
  if(this.mode!=='library'||!this.caps?.sealedResearchResultList)return;
  await this.work((signal,c)=>this.loadResultPage(undefined,signal,c));
 }
 private async loadResultPage(token:string|undefined,signal:AbortSignal,c:AbortController,restoreId?:string){
  this.resultRoot=true;this.libraryResults=undefined;this.libraryPage=undefined;this.libraryPageDepth=0;this.librarySnapshot=undefined;this.libraryView?.applyHostMessage({version:1,type:'library.clear'});this.renderLibraryNavigation();
  // Each bounded page replaces the current result scope. This avoids
  // accumulating an unbounded list or permitting selection from older pages.
  const page=await this.backend.sealedResults(token,signal);if(!this.current(c))return;
  this.libraryResults=page;this.libraryPage=page;this.publishLibrary();
  const item=(restoreId&&page.items.find(i=>i.id===restoreId))||page.items[0];if(item)await this.fetchLibraryItem(item,signal,c);
 }
 private async loadOrdinaryLibraryPage(token:string,signal:AbortSignal,c:AbortController){
  if(this.resultRoot||!this.caps?.libraryPagination||this.libraryPage?.nextToken!==token)return;
  const depth=this.libraryPageDepth+1;
  // Replacement, not append. The prior issued rows cease to be selectable
  // before the fresh read and never reappear after an ambiguous failure.
  this.libraryPage=undefined;this.librarySnapshot=undefined;this.libraryView?.applyHostMessage({version:1,type:'library.clear'});this.renderLibraryNavigation();
  const page=await this.backend.libraryPage(token,signal);if(!this.current(c))return;
  this.libraryPage=page;this.libraryPageDepth=depth;this.publishLibrary();
  const item=page.items[0];if(item)await this.fetchLibraryItem(item,signal,c);
 }
 private async fetchLibraryItem(item:LibraryItemSummary,signal:AbortSignal,c:AbortController){
  const epoch=this.nativeReader?.epoch();
  const message=await this.backend.selectItem(item,signal,this.resultRoot);if(!this.current(c))return;
  if(message.type!=='library.snapshot'||!message.snapshot.detail)throw new Error('Missing item');
  // selectItem already validated the closed detail-only reply and exact
  // selected row. Bind only the current physical ready epoch, and let
  // publishLibrary validate the outer list/detail coordinates again.
  const reader=this.nativeReader?.present(epoch,message.snapshot.nativeReader);
  if(epoch!==undefined&&epoch===this.nativeReader?.epoch()&&this.readerRefreshEpoch===epoch)this.readerRefreshEpoch=undefined;
  this.publishLibrary(message.snapshot.detail,message.snapshot.locale,reader);
 }
 private onLibraryIntent(intent:LibraryIntent){
  const state=this.librarySnapshot;if(this.mode!=='library'||!state)return;
  const command=matchLibraryIntent(state,intent);
  if(command?.kind==='open_native_document'){
   // Only the actual visible shared LibraryView trusted click can issue
   // this exact matched, one-use command. Consume the choices before post.
   if(!this.busy)this.nativeReader?.dispatch(command,()=>this.clearNativeReaderProjection());
   return;
  }
  if(command?.kind==='load_more'){
   const token=this.resultRoot?this.libraryResults?.nextToken:this.caps?.libraryPagination?this.libraryPage?.nextToken:undefined;
   if(token)void this.work((signal,c)=>this.resultRoot?this.loadResultPage(token,signal,c):this.loadOrdinaryLibraryPage(token,signal,c));return;
  }
  if(command?.kind!=='select_item')return;
  const item=state.items.find(x=>x.id===command.itemId&&x.revision===command.expectedRevision);if(item)void this.work((signal,c)=>this.fetchLibraryItem(item,signal,c));
 }
 private closeRowTooltip(){this.rowTooltip?.remove();this.rowTooltip=undefined}
 private bindRowTooltip(row:HTMLElement,text:string){
   row.setAttribute('aria-description',text);const show=()=>{this.closeRowTooltip();if(!row.isConnected)return;const tip=el('div','browser-row-tooltip',text);this.shell.append(tip);this.rowTooltip=tip;const r=row.getBoundingClientRect(),size=tip.getBoundingClientRect();tip.style.left=Math.max(6,Math.min(document.documentElement.clientWidth-size.width-6,r.left+12))+'px';tip.style.top=Math.max(6,Math.min(document.documentElement.clientHeight-size.height-6,r.bottom+4))+'px'};
   row.addEventListener('pointerenter',show);row.addEventListener('focus',show);for(const event of ['pointerleave','blur','pointerdown'])row.addEventListener(event,()=>this.closeRowTooltip());
 }
 private renderResearchTree(){
  this.closeRowTooltip();this.tree.replaceChildren();if(!this.projectPage)return;
  this.tree.append(el('div','browser-research-heading',this.locale==='en-US'?'Research':'研究'));
  const projectRows=this.projectPage.projects;
  for(const p of projectRows){
   const active=p.id===this.project?.id;const expanded=active&&this.expanded;
   const row=el('div','browser-project-row');row.classList.toggle('selected',active);
   if(this.caps?.researchProgress){
    const toggle=button('',()=>{if(active){this.expanded=!this.expanded;this.renderResearchTree()}else void this.selectProject(p)},'browser-tree-toggle');
    toggle.append(this.glyph(expanded?'chevron-down':'chevron-right'));toggle.title=expanded?'折叠':'展开';toggle.setAttribute('aria-label',toggle.title+' '+p.name);toggle.setAttribute('aria-expanded',String(expanded));row.append(toggle);
   }
   const item=this.caps?.researchProgress?button('',()=>void this.selectProject(p),'browser-tree-row'):el('div','browser-tree-row static');
   item.setAttribute('aria-label',p.name);item.append(this.glyph('research'),el('span','browser-row-title',p.name));
   if(active&&this.projectSnapshot?.progress){const counts=this.projectSnapshot.progress.taskCounts;item.append(el('small','browser-count',counts.done+'/'+counts.total))}row.append(item);this.tree.append(row);
   const main=this.coordinatorSnapshot?.projectId===p.id&&this.coordinatorSnapshot.generation===p.generation?this.coordinatorSnapshot.main:undefined;
   if(expanded&&main){const entry=button('',()=>void this.selectCoordinator(p),'browser-tree-row task coordinator');entry.style.paddingInlineStart='32px';entry.setAttribute('aria-label',main.title??main.name);entry.append(this.glyph('agent-coordinator'),el('span','browser-row-title',main.title??main.name),el('small','browser-count',main.todoCounts.done+'/'+main.todoCounts.total));entry.classList.toggle('selected',this.coordinatorSelected);this.tree.append(entry)}
   if(expanded&&this.projectSnapshot?.progress?.tasks){
    const tasks=this.projectSnapshot.progress.tasks,ids=new Map(tasks.map(t=>[t.id,t]));const emitted=new Set<string>();
    const emit=(id:string,depth:number)=>{const task=ids.get(id);if(!task||emitted.has(id))return;emitted.add(id);
     const item=this.projectSnapshot?.progress?.canSelectTask?button('',()=>void this.selectTask(p,task.id),'browser-tree-row task'):el('div','browser-tree-row task static');
     const display=taskDisplayTitle(task.title,task.permanentTitle);item.style.paddingInlineStart=(32+Math.min(depth,6)*10)+'px';item.setAttribute('aria-label',display);if(display!==task.title)this.bindRowTooltip(item,'原始任务：'+task.title);item.classList.toggle('selected',!this.coordinatorSelected&&this.researchSnapshot?.taskId===task.id);
     // Role is drawn only from independently recorded actual actor data.
     const role=task.actualAgent?.role??task.assignedRole?.role;item.append(this.glyph(role?'agent-'+role:'list'));if(!task.actualAgent?.role&&task.assignedRole)item.setAttribute('aria-description','已分派 '+task.assignedRole.name);
     item.dataset.taskStatus=task.status;
     item.append(el('span','browser-row-title',display),el('small','browser-count',task.todoCounts.done+'/'+task.todoCounts.total));this.tree.append(item);
     for(const child of tasks)if(child.parentId===id)emit(child.id,depth+1);
    };
    for(const task of tasks)if(!task.parentId||!ids.has(task.parentId))emit(task.id,0);for(const task of tasks)emit(task.id,0);
    if(this.projectSnapshot.progress.hasMoreTasks){const note=el('small','browser-truncated','…');note.title='仅显示已加载任务';this.tree.append(note)}
   }
  }
  if(this.projectPage.hasMore){
   const token=this.caps?.researchPagination?this.projectPage.nextToken:undefined;
   if(token){const next=button(this.locale==='en-US'?'Next page':'下一页',()=>void this.loadMoreProjects(token),'browser-more-chats ghost');this.tree.append(next);}
   else{const note=el('small','browser-truncated','…');note.title='仅显示已加载研究';this.tree.append(note)}
  }
  if(this.caps?.independentChatRead&&this.chatPage){
   const title=el('div','browser-research-heading browser-chat-heading',this.locale==='en-US'?'Chats':'对话');
   const nativeCreate=this.host==='native-read'?this.menuDispatcher.presentIndependentCreate(this.mode):undefined;
   if(nativeCreate||this.caps.independentChatCreate){const add=button('',()=>{},'browser-tree-toggle');add.append(this.glyph('add'));add.title=this.locale==='en-US'?'New conversation':'新建对话';add.setAttribute('aria-label',add.title);
    add.onclick=event=>{if(nativeCreate)this.createNativeIndependent(nativeCreate,event);else if(this.host==='browser-preview')void this.createChat()};title.append(add);}
   this.tree.append(title);
   for(const chat of this.chatPage.chats){const label=chat.title||(this.locale==='en-US'?'New conversation':'新对话');
    const row=button('',()=>void this.selectChat(chat),'browser-tree-row task');row.append(this.glyph('chat'),el('span','browser-row-title',label));row.classList.toggle('selected',this.chatHistory?.summary.id===chat.id);row.setAttribute('aria-label',label);this.tree.append(row);
   }
   if(this.chatPage.hasMore){if(this.chatPage.nextBefore){const more=button(this.locale==='en-US'?'More conversations':'更多对话',()=>void this.loadMoreChats(),'browser-more-chats ghost');this.tree.append(more);}
    else this.tree.append(el('small','browser-truncated',this.locale==='en-US'?'More conversations exist':'还有更多记录'));}
  }
 }
 /** The actual physical host's menu capability is read after a genuine
  * current catalog/ready edge, never inferred from the native URL or a
  * browser-create capability. No repeated polls, only one presentation. */
 private refreshNativeChatCapability(){
  if(!this.nativeChatCapabilityWanted||this.disposed||this.host!=='native-read'||this.mode!=='research'||!this.chatPage||!this.caps?.independentChatRead||!this.nativeMenu||this.busy||this.nativeTask?.pending()||this.settingsDialog?.open||this.openMenu!==undefined||document.hidden)return;
  this.nativeChatCapabilityWanted=false;this.nativeMenu.request();this.renderResearchTree();
 }
 private createNativeIndependent(presentation:object,event:MouseEvent){
  if(!event.isTrusted||this.host!=='native-read'||this.disposed||this.mode!=='research'||!this.chatPage||!this.caps?.independentChatRead||this.busy||this.nativeTask?.pending()||this.settingsDialog?.open)return;
  // The existing real owner may change its selected actor. Withdraw the old
  // local action projection before any potentially admitted menu request.
  this.nativeChatCapabilityWanted=false;this.taskRefreshPending=false;this.stopNativeTaskPoll();this.nativeTask?.invalidateSelection();this.clearNativeTaskProjection();
  this.nativeChatCreateAnchor=this.active;
  if(!this.menuDispatcher.dispatchIndependentCreate(presentation))this.nativeChatCreateAnchor=undefined;
  this.renderResearchTree();
 }
 private nativeIndependentCreated(){
  if(this.disposed||this.host!=='native-read'||this.mode!=='research'||!this.caps?.independentChatRead)return;
  this.nativeChatCatalogRefreshPending=true;this.refreshNativeChatCatalog();
 }
 private refreshNativeChatCatalog(){
  if(!this.nativeChatCatalogRefreshPending||this.disposed||this.host!=='native-read'||this.mode!=='research'||!this.caps?.independentChatRead||this.busy||this.nativeTask?.pending()||this.settingsDialog?.open||document.hidden)return;
  this.nativeChatCatalogRefreshPending=false;
  // A durable native settlement does not identify a row or authorize native
  // navigation. Reread only the actual list; if the user has not navigated
  // since the originating click, retire the old displayed selection.
  const retireSelection=this.nativeChatCreateAnchor!==undefined&&this.nativeChatCreateAnchor===this.active;
  this.nativeChatCreateAnchor=undefined;this.taskRefreshPending=false;this.stopNativeTaskPoll();this.stopBoardPoll();
  void this.work(async(signal,c)=>{
   const page=await this.backend.independentChats(undefined,signal);if(!this.current(c)||this.mode!=='research')return;
   this.chatPage=page;
   if(retireSelection){this.clearProjectSelection();this.leaveIndependent();}
   this.renderResearchTree();this.rememberSelection();this.nativeChatCapabilityWanted=true;
   // A user-selected different actual conversation stays displayed. Only
   // its ordinary read-only refresh may restore a genuine current actor.
   if(!retireSelection&&this.selectedNativeTask())this.taskRefreshPending=true;
   if(!retireSelection&&this.researchBoard)this.scheduleBoardPoll();
  });
 }
 private async loadIndependentChat(row:IndependentChatSummary,signal:AbortSignal,c:AbortController){
  const page=await this.backend.independentHistory(row,undefined,signal);if(!this.current(c))return;
  // All scope changes happen only after the new exact history is verified.
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.researchView?.detachNativeTaskPort();this.researchView?.applyHostMessage({version:1,type:'research.clear'});this.researchView=undefined;
  this.project=undefined;this.projectSnapshot=undefined;this.coordinatorSnapshot=undefined;this.coordinatorSelected=false;this.researchSnapshot=undefined;this.handoffHistory=undefined;
  const reuse=this.chatHistory?.summary.id===row.id&&this.chatView!==undefined;
  this.chatHistory=appendStandaloneHistory(undefined,page);
  if(!reuse){this.chatView?.detachNativeTaskPort();this.chatView=new IndependentChatView(this.content,this.locale,{more:()=>void this.loadMoreHistory(),refresh:()=>void this.refreshChat()});if(this.nativeTask)this.chatView.attachNativeTaskPort(this.nativeTask)}
  this.chatView!.render(this.chatHistory,reuse);this.renderResearchTree();this.rememberSelection();
 }
 private async selectChat(row:IndependentChatSummary){
  if(this.mode!=='research'||!this.caps?.independentChatRead||!this.chatPage?.chats.some(r=>r.id===row.id&&r.revision===row.revision))return;
  const epoch=this.nativeTask?.epoch(),permit=this.nativeTask?.captureSelection({kind:'independent',chatId:row.id});
  this.stopBoardPoll();await this.work(async(signal,c)=>{await this.loadIndependentChat(row,signal,c);await this.presentNativeTask(c,epoch,permit)});
 }
 private clearProjectSelection(){
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.project=undefined;this.projectSnapshot=undefined;this.coordinatorSnapshot=undefined;this.coordinatorSelected=false;this.researchSnapshot=undefined;this.handoffHistory=undefined;
  this.researchView?.applyHostMessage({version:1,type:'research.clear'});
 }
 private async loadMoreProjects(token:string){
  if(this.mode!=='research'||!this.caps?.researchPagination||this.projectPage?.nextToken!==token)return;
  const depth=this.projectPageDepth+1,chat=this.chatHistory?.summary,epoch=this.nativeTask?.epoch();
  this.stopBoardPoll();
  await this.work(async(signal,c)=>{
   // Never keep rows, a board, task selection or action rights from a page
   // which no longer has the actual backend's issued-row witness.
   this.clearProjectSelection();this.projectPage=undefined;this.renderResearchTree();
   const page=await this.backend.projectsPage(token,signal);if(!this.current(c))return;
   this.projectPage=page;this.projectPageDepth=depth;this.projectPageRefreshNeeded=false;this.renderResearchTree();this.rememberSelection();
   // Independent conversation is not a project row. Reissue only its exact
   // current archived history if it was already displayed; never start it.
   if(chat&&this.chatHistory?.summary===chat){await this.loadIndependentChat(chat,signal,c);await this.presentNativeTask(c,epoch)}
  });
 }
 private async loadMoreChats(){
  const cursor=this.chatPage?.nextBefore;if(this.mode!=='research'||!cursor)return;
  await this.work(async(signal,c)=>{const page=await this.backend.independentChats(cursor,signal);if(!this.current(c)||!this.chatPage)return;const chats=[...this.chatPage.chats,...page.chats];if(new Set(chats.map(r=>r.id)).size!==chats.length||chats.length>256)throw Error('Invalid conversation page');this.chatPage={...page,chats};this.renderResearchTree()});
 }
 private async loadMoreHistory(){
  const history=this.chatHistory;if(!history?.next||!this.chatView)return;
  const epoch=this.nativeTask?.epoch();await this.work(async(signal,c)=>{const page=await this.backend.independentHistory(history.summary,history.next,signal);if(!this.current(c)||this.chatHistory!==history)return;this.chatHistory=appendStandaloneHistory(history,page);this.chatView?.render(this.chatHistory,true);await this.presentNativeTask(c,epoch)});
 }
 private async refreshChat(){
  const id=this.chatHistory?.summary.id;if(!id)return;
  const epoch=this.nativeTask?.epoch();await this.work(async(signal,c)=>{
   let page=await this.backend.independentChats(undefined,signal);if(!this.current(c))return;const all=[...page.chats];
   while(!all.some(r=>r.id===id)&&page.nextBefore&&all.length<256){page=await this.backend.independentChats(page.nextBefore,signal);if(!this.current(c))return;all.push(...page.chats);}
   this.chatPage={...page,chats:all};const row=all.find(r=>r.id===id);if(!row)throw Error('Conversation no longer available');await this.loadIndependentChat(row,signal,c);await this.presentNativeTask(c,epoch);
  });
 }
 private async createChat(){
  if(this.mode!=='research'||!this.caps?.independentChatCreate||!this.chatPage||this.busy)return;
  const id=crypto.randomUUID();
  await this.work(async(signal,c)=>{
   const row=await this.backend.createIndependentChat(id,signal);if(!this.current(c)||!this.chatPage)return;
   const chats=[row,...this.chatPage.chats];this.chatPage={...this.chatPage,chats};await this.loadIndependentChat(row,signal,c);
  });
 }
 private leaveIndependent(){
  if(!this.chatHistory)return;
  this.chatView?.detachNativeTaskPort();this.chatHistory=undefined;this.chatView=undefined;this.content.replaceChildren();
  this.researchView=new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)},undefined,undefined,undefined,q=>this.navigateHandoff(q),q=>this.detailHandoff(q));if(this.nativeTask)this.researchView.attachNativeTaskPort(this.nativeTask);
 }
 private publishResearch(snapshot:ResearchSnapshot,animateArchive=false){
  if(!this.researchView)return;this.coordinatorSelected=false;this.handoffHistory=undefined;
  // Project rows open the actual dependency board. Individual task selection
  // still uses the original verified task projection and existing ResearchView.
  const project=this.project,board=project?projectBoardProjection(project,snapshot,this.coordinatorSnapshot):undefined;
  if(project&&board){
   const same=this.researchBoard&&this.boardScope?.projectId===board.projectId&&this.boardScope.generation===board.generation;
   if(same&&this.researchBoard!.update(board)){/* exact same journal scope; retain visual queue and graph coordinates */}
   else{this.researchBoard?.dispose();this.researchView.applyHostMessage({version:1,type:'research.clear'});
    const mount=createBoardGraphMount({layout:(input,viewport)=>layoutTopologyForViewport(input,viewport),fit:topologyFitScale,routeCommunication:(layout,edge)=>routeTopologyEdge(layout as TopologyLayout,edge)},()=>this.locale,this.caps?.researchTaskDetails===true?async(query,signal)=>{const p=this.project,s=this.projectSnapshot;if(!p||!s||!this.researchBoard||this.mode!=='research'||p.id!==query.projectId||p.generation!==query.generation||s.revision!==query.revision||signal.aborted)return;return this.backend.taskCardDetails(p,s,query,signal)}:undefined);
    // Capability absence is real. Do not derive a fake event timeline from
    // current-state project tasks/checklists or create an inferred Coordinator.
    const track=this.caps?.researchProgressEvents===true?createBoardTrackMount(()=>this.researchBoard?.graph,()=>this.locale):undefined;
    this.researchBoard=new ResearchBoardShell(this.content,board,mount,track,(id,kind)=>{const p=this.project;if(p){if(kind==='coordinator')void this.selectCoordinator(p);else void this.selectTask(p,id)}},this.caps?.researchEvidence===true?async(q,signal)=>{const p=this.project,s=this.projectSnapshot;if(!p||!s||!this.researchBoard||this.mode!=='research'||signal.aborted||p.id!==q.projectId||p.generation!==q.generation||s.revision!==q.viewRevision)return;return this.backend.researchEvidence(p,s,q,signal)}:undefined);
    this.boardScope={projectId:board.projectId,generation:board.generation,cursor:'0',baseline:false,entrance:animateArchive};
   }
   this.researchSnapshot=snapshot;this.renderResearchTree();this.rememberSelection();this.scheduleBoardPoll(80);return;
  }
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  // New explicit host fetch may use same journal revision for another view.
  // Clear presentation only on explicit navigation; no old data is rebound.
  if(this.researchSnapshot?.projectId!==snapshot.projectId||this.researchSnapshot.taskId!==snapshot.taskId||this.researchSnapshot.revision>=snapshot.revision)this.researchView.applyHostMessage({version:1,type:'research.clear'});
  if(!this.researchView.applyHostMessage({version:1,type:'research.snapshot',snapshot}))throw new Error('Invalid research projection');
  this.researchSnapshot=snapshot;this.renderResearchTree();this.rememberSelection();
 }
 private stopBoardPoll(){if(this.boardTimer!==undefined){clearTimeout(this.boardTimer);this.boardTimer=undefined}this.boardPoll?.abort();this.boardPoll=undefined}
 private scheduleBoardPoll(delay=1500){if(!this.researchBoard||!this.caps?.researchProgressEvents||this.mode!=='research'||this.boardTimer!==undefined||this.boardPoll)return;this.boardTimer=window.setTimeout(()=>{this.boardTimer=undefined;void this.pollBoard()},delay)}
 private async pollBoard(){
  if(!this.researchBoard||!this.boardScope||!this.project||!this.caps?.researchProgressEvents||this.mode!=='research')return;
  if(this.busy||document.hidden||this.nativeTask?.pending()){this.scheduleBoardPoll();return}const id=this.project.id,c=new AbortController();this.boardPoll=c;const signal=c.signal,valid=()=>this.boardPoll===c&&!signal.aborted&&this.mode==='research'&&this.project?.id===id&&!!this.researchBoard;
  try{
   const prior=this.project,depth=this.projectPageDepth;
   const native=this.caps?.researchPagination===true;
   const reissued=native&&this.projectPageRefreshNeeded?await reissueIndexPage(depth,()=>this.backend.projects(signal),t=>this.backend.projectsPage(t,signal),valid):undefined;
   const page=native?(reissued?.page??this.projectPage):await this.backend.projects(signal);if(!valid()||!page)return;
   // Native selectProject refreshes a current issued project without
   // consuming the page token. Root GET on every poll would reset page 2+.
   const p=(!reissued||reissued.depth===depth)&&page.projects.find(row=>row.id===id&&(!native||row.generation===prior?.generation&&row.name===prior?.name));
   if(reissued){this.projectPage=page;this.projectPageDepth=reissued.depth;this.projectPageRefreshNeeded=false}
   if(!p){if(native){this.clearProjectSelection();this.renderResearchTree();this.rememberSelection()}return}
   const scoped=await this.backend.selectProject(p,signal);if(!valid())return;this.project=p;this.projectPage=page;this.projectSnapshot=scoped;await this.loadCoordinator(p,scoped,signal);if(!valid())return;this.publishResearch(scoped);if(!valid()||!this.boardScope)return;
   const scope=this.boardScope,graph=projectBoardProjection(p,scoped,this.coordinatorSnapshot);if(!graph)return;const batch=await this.backend.boardEvents(p,scoped,scope.cursor,signal);if(!valid()||scope!==this.boardScope)return;const records=projectBoardEvents(batch,graph,this.locale);if(!records)return;
   const shell=this.researchBoard!;
   if(!scope.baseline||batch.historyGap){if(!await shell.baseline(records,scope.entrance&&!batch.historyGap))throw Error('Board baseline admission rejected');scope.baseline=true;scope.entrance=false}
   else for(const record of records){if(!valid()||scope!==this.boardScope)return;if(!await shell.append(record,record.id))throw Error('Board event admission rejected')}
   if(valid()&&scope===this.boardScope)scope.cursor=batch.highWaterSequence;
  }catch{/* Stale/failed view requires a new non-animated baseline; no replay. */if(valid()&&this.boardScope){this.boardScope.cursor='0';this.boardScope.baseline=false;this.boardScope.entrance=false}}
  finally{if(this.boardPoll===c){this.boardPoll=undefined;this.scheduleBoardPoll()}}
 }
 private async loadCoordinator(project:ResearchProject,snapshot:ResearchSnapshot,signal:AbortSignal){
   if(!this.caps?.researchCoordinatorProgress){this.coordinatorSnapshot=undefined;return}
   const actual=await this.backend.coordinator(project,snapshot,signal);
   if(!signal.aborted&&this.project?.id===project.id&&this.projectSnapshot===snapshot)this.coordinatorSnapshot=actual;
 }
 private async loadCoordinatorHistory(project:ResearchProject,snapshot:ResearchSnapshot,signal:AbortSignal){
   const scope=this.coordinatorSnapshot;if(!this.caps?.researchCoordinatorHistory||!scope?.main)return undefined;
   return this.backend.coordinatorHistory(project,snapshot,scope,signal);
 }
 private activateCoordinator(project:ResearchProject,expectedConversationId:string,history?:CoordinatorHistorySnapshot){
   const current=this.coordinatorSnapshot,main=current?.main;if(!main||!current||main.conversationId!==expectedConversationId||this.project?.id!==project.id||current.projectId!==project.id||current.generation!==project.generation||current.viewRevision!==this.projectSnapshot?.revision||!this.researchView)return;
   this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
   this.handoffHistory=undefined;if(this.researchView.applyCoordinatorSnapshot(current,history)){this.coordinatorSelected=true;this.renderResearchTree();this.rememberSelection()}
 }
 private async selectCoordinator(project:ResearchProject,explicit=true){
   const main=this.coordinatorSnapshot?.main;if(!main||this.project?.id!==project.id||this.coordinatorSnapshot?.projectId!==project.id)return;
   const expected=main.conversationId,epoch=this.nativeTask?.epoch(),permit=explicit?this.nativeTask?.captureSelection({kind:'coordinator',projectId:project.id,generation:project.generation,conversationId:expected}):undefined;this.stopBoardPoll();
   await this.work(async(signal,c)=>{const scoped=await this.backend.selectProject(project,signal);if(!this.current(c))return;this.projectSnapshot=scoped;await this.loadCoordinator(project,scoped,signal);if(!this.current(c))return;
    if(this.coordinatorSnapshot?.main?.conversationId!==expected){this.publishResearch(scoped);return}const history=await this.loadCoordinatorHistory(project,scoped,signal);if(!this.current(c))return;this.activateCoordinator(project,expected,history);await this.loadCoordinatorHandoffs(signal,c);await this.presentNativeTask(c,epoch,permit);
   });
 }
 private async selectProject(project:ResearchProject){
  if(this.mode!=='research'||!this.caps?.researchProgress||!this.projectPage?.projects.some(p=>p.id===project.id&&p.generation===project.generation))return;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   const snapshot=await this.backend.selectProject(project,signal);if(!this.current(c))return;
   this.leaveIndependent();this.project=project;this.expanded=true;this.projectSnapshot=snapshot;await this.loadCoordinator(project,snapshot,signal);if(!this.current(c))return;this.publishResearch(snapshot,true);
  });
 }
 private async selectTask(project:ResearchProject,taskId:string,explicit=true){
  if(this.mode!=='research'||!this.caps?.researchProgress||project.id!==this.project?.id||!this.projectSnapshot?.progress?.canSelectTask||!this.projectSnapshot.progress.tasks?.some(task=>task.id===taskId))return;
  const epoch=this.nativeTask?.epoch(),permit=explicit?this.nativeTask?.captureSelection({kind:'task',projectId:project.id,generation:project.generation,taskId}):undefined;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   // Always reopen exact project scope: a polling read can otherwise have
   // replaced the held view just before the user's real task selection.
   const scoped=await this.backend.selectProject(project,signal);
   if(!this.current(c))return;this.projectSnapshot=scoped;await this.loadCoordinator(project,scoped,signal);if(!this.current(c))return;
   const selected=await this.backend.selectTask(project,scoped,taskId,signal);if(!this.current(c))return;
   this.projectSnapshot=scoped;this.publishResearch(selected);await this.loadTaskHistory(project,selected,signal,c);await this.presentNativeTask(c,epoch,permit);
  });
 }
 private async loadTaskHistory(project:ResearchProject,snapshot:ResearchSnapshot,signal:AbortSignal,owner:AbortController){
   const attemptId=snapshot.progress?.lastAttemptId;
   if(attemptId&&this.caps?.researchTaskHistory&&snapshot.progress?.attempts?.some(a=>a.id===attemptId)){
    try{const history=await this.backend.taskHistory(project,snapshot,attemptId,signal);if(this.current(owner)&&this.researchSnapshot===snapshot)this.researchView?.applyTaskHistory(history)}catch{/* do not invent archived turns */}
   }
   if(this.current(owner)&&this.researchSnapshot===snapshot)await this.loadHandoffs({projectId:project.id,generation:project.generation,viewRevision:snapshot.revision,participant:{kind:'task',id:snapshot.taskId}},signal,owner);
 }
 private async loadCoordinatorHandoffs(signal:AbortSignal,owner:AbortController){
  const c=this.coordinatorSnapshot;if(c?.main&&this.coordinatorSelected)await this.loadHandoffs({projectId:c.projectId,generation:c.generation,viewRevision:c.viewRevision,participant:{kind:'coordinator',id:c.main.conversationId}},signal,owner)
 }
 private async loadHandoffs(q:HandoffQuery,signal:AbortSignal,owner:AbortController){
  if(!this.caps?.researchHandoffHistory||!this.current(owner))return;
  try{const h=await this.backend.handoffHistory(q,signal);if(this.current(owner)&&this.researchView?.applyHandoffHistory(h))this.handoffHistory=h}catch{/* unavailable, no fictional cards */}
 }
 private navigateHandoff(query:HandoffNavigation){
  const h=this.handoffHistory,q=h&&matchHandoffNavigation(h,query),project=this.project;if(!q||!project||project.id!==q.projectId||project.generation!==q.generation||this.busy)return;
  if(q.target.kind==='task'&&this.projectSnapshot?.progress?.tasks?.some(r=>r.id===q.target.id))void this.selectTask(project,q.target.id);
  else if(q.target.kind==='coordinator'&&this.coordinatorSnapshot?.main?.conversationId===q.target.id)void this.selectCoordinator(project);
 }
 private async detailHandoff(query:HandoffDetailQuery){
  const history=this.handoffHistory,q=history&&matchHandoffDetail(history,query);if(!history||!q||this.busy||this.nativeTask?.pending())return;
  const epoch=this.nativeTask?.epoch();
  try{const d=await this.backend.handoffDetail(history,q,this.active?.signal);if(this.handoffHistory===history){const selection=this.selectedNativeTask();if(selection)await this.nativeTask?.present(epoch,selection);return d}}catch{/* unavailable */}
 }
 private onResearchIntent(intent:CommandEnvelope){
  if(this.mode!=='research'||!this.project||!this.projectSnapshot||this.researchSnapshot!==this.projectSnapshot||intent.type!=='research.intent'||intent.version!==1||intent.projectId!==this.project.id||intent.taskId!==this.project.id||intent.expectedRevision!==this.projectSnapshot.revision||intent.command.kind!=='select_task')return;
  void this.selectTask(this.project,intent.command.taskId);
 }
}
/** Identical renderer and layout for the development HTTP and future native
 * owner hosts. Passing a native host changes only lifetime/storage/transport,
 * not presentation or authority. The marker below merely prevents HTTP
 * autostart; it cannot create an owner connection. */
export function mountBrowserWorkbench(root:HTMLElement,backend:BrowserReadHost=new BrowserReadHost(),host:BrowserWorkbenchHost=backend.hostMode,notifications?:NativeNotificationPort){
 const workbench=new BrowserWorkbench(root,backend,host,notifications);return {workbench,ready:workbench.start()};
}
const root=typeof document==='undefined'?null:document.getElementById('browser-root');
if(root&&!root.hasAttribute('data-litshop-native-host')){
 const host=workbenchHostMode(document.URL);
 if(host)void mountBrowserWorkbench(root,host==='native-read'?BrowserReadHost.nativeRead():new BrowserReadHost()).ready;
}
