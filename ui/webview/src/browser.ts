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
import {ResearchBoardShell,projectBoardProjection} from './research-board-shell.js';
import {createBoardGraphMount} from './research-board-graph.js';
import {layoutTopologyForViewport,topologyFitScale,routeTopologyEdge,type TopologyLayout} from './topology-layout.js';
import {createBoardTrackMount,projectBoardEvents,type BoardStreamRecord} from './research-board-events.js';
import {taskDisplayTitle,type CommandEnvelope,type ResearchSnapshot} from './contracts.js';
import {BrowserNotificationInbox,notificationText,notificationSource,notificationFocusAfterUpdate,type NotificationFocus} from './browser-notifications.js';
import {BrowserReadHost,previewErrorCategory,parsePreviewSelection,refreshedStylesheet,type AssetsVersion,type PreviewSelection,type BrowserCapabilities,type LibraryPage,type SealedResultLibraryPage,type ProjectPage,type ResearchProject,type IndependentChatPage,type IndependentChatSummary} from './browser-host.js';
import {projectSidebarTaskRows,researchSidebarRenderKey,sidebarSectionSplit,sidebarVisualDepth,sidebarMeasuredWidth,sidebarWidthRange} from './sidebar-tree.js';
import {BrowserMenubar,type Menu} from './browser-menubar.js';
type Mode='library'|'research';
type SidebarSection='library'|'research'|'chats';
// Exact native desktop_app_menu order and full i18n labels; no invented
// command labels. Only the currently wired read-only navigation can execute.
const menus:Menu[]=[
 {zh:'文件',en:'File',entries:[{zh:'新建文献',en:'New literature item'},{zh:'导入文献包…',en:'Import literature package…'},{zh:'导出文献包…',en:'Export literature package…'},{zh:'从 Zotero 导入…',en:'Import from Zotero…'},{zh:'文献库配置',en:'Library configuration'}]},
 {zh:'编辑',en:'Edit',entries:[{zh:'查找',en:'Find'},{zh:'高级搜索',en:'Advanced search'},{zh:'批量编辑',en:'Batch edit'},{zh:'重复文献',en:'Find duplicate literature'},{zh:'设置',en:'Settings'}]},
 {zh:'视图',en:'View',entries:[{zh:'文献库',en:'Library',action:'library'},{zh:'显示 / 隐藏右侧栏',en:'Toggle inspector',action:'inspector'},{zh:'更多 / 默认列',en:'More / default columns'},{zh:'显示 / 隐藏阅读导航',en:'Toggle reader navigation'}]},
 {zh:'工具',en:'Tools',entries:[{zh:'同步',en:'Synchronization'},{zh:'备份与恢复',en:'Backup and recovery'},{zh:'插件',en:'Plugins'},{zh:'引用',en:'Citations'},{zh:'文献检索',en:'Literature search'},{zh:'研究工作台',en:'Research workspace',action:'research'},{zh:'打开浮动 Agent 对话',en:'Open floating Agent chat'},{zh:'Agent 配置',en:'Agent settings',action:'agent-settings'},{zh:'高级操作',en:'Advanced operations'}]},
 {zh:'帮助',en:'Help',entries:[{zh:'关于 litshop',en:'About litshop'}]},
];

const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const button=(text:string,action:()=>void,cls='')=>{const b=el('button',cls,text);b.type='button';b.onclick=action;return b};
class BrowserWorkbench{
 private caps?:BrowserCapabilities;
 private mode?:Mode;
 private active?:AbortController;
 private shell=el('div','browser-shell');
 private menuBar=el('div','browser-app-menu');
 private menubar:BrowserMenubar;
 private locale:'zh-CN'|'en-US'=document.documentElement.lang.startsWith('en')?'en-US':'zh-CN';
 private inspectorVisible=true;
 private nav=el('nav','browser-nav');
 private sidebar=el('aside','browser-sidebar');
 private tree=el('div','browser-tree');
 private expanded=true;
 private readonly collapsedSidebarSections=new Set<SidebarSection>();
 private readonly sidebarScroll=new Map<SidebarSection,number>();
 private sidebarResearchShare=.5;
 private sidebarSectionDrag?:{id:number;offset:number};
 private taskBranchScope?:string;
 private researchSidebarKey?:string;
 private readonly collapsedTaskBranches=new Set<string>();
 private content=el('main','browser-content');
 private status=el('div','browser-status');
 private statusFooter=el('footer','browser-global-status');
 private notifications=new BrowserNotificationInbox();
 private notificationButton?: HTMLButtonElement;
 private notificationPopover?:HTMLElement;
 private notificationTimer?:number;
 private sidebarWidth=228;
 private rowTooltip?:HTMLElement;
 private sidebarCollapsed=false;
 private settingsDialog?:HTMLDialogElement;
 private libraryView?:LibraryView;
 private researchView?:ResearchView;
 private researchBoard?:ResearchBoardShell<BoardStreamRecord>;
 private boardScope?:{projectId:string;generation:string;cursor:string;baseline:boolean;entrance:boolean};
 private boardTimer?:number;
 private boardPoll?:AbortController;
 private libraryPage?:LibraryPage;
 private libraryResults?:SealedResultLibraryPage;private resultRoot=false;
 private librarySnapshot?:LibrarySnapshot;
 private projectPage?:ProjectPage;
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
 private static readonly selectionKey='litshop-preview-selection-v1';
 constructor(root:HTMLElement,private readonly backend:BrowserReadHost){
  const header=el('header','browser-header');const mark=el('div','browser-mark');mark.append(this.glyph('app-mark'));header.append(mark,this.menuBar);this.menuBar.setAttribute('role','menubar');
  this.menubar=new BrowserMenubar(this.menuBar,menus,entry=>!!entry.action&&(entry.action!=='inspector'||this.mode==='library'),entry=>{const action=entry.action;if(action==='library'||action==='research')void this.switchMode(action);else if(action==='inspector'){this.inspectorVisible=!this.inspectorVisible;this.shell.dataset.inspector=String(this.inspectorVisible)}else if(action==='agent-settings')this.openSettings()});
  this.status.setAttribute('role','status');this.status.hidden=true;
  const surface=el('div','browser-surface');surface.append(this.content);this.tree.addEventListener('scroll',()=>this.closeRowTooltip(),{passive:true});this.sidebar.append(this.tree);this.installSidebarSectionDrag();const body=el('div','browser-workbench-body');const splitter=el('div','browser-sidebar-splitter');splitter.setAttribute('role','separator');splitter.setAttribute('aria-orientation','vertical');splitter.setAttribute('aria-label','侧栏宽度');splitter.tabIndex=0;
  this.installSplitter(splitter,body);body.append(this.nav,this.sidebar,splitter,surface);
  const bell=button('',()=>this.toggleNotifications(),'browser-notification');bell.setAttribute('aria-label',this.locale==='en-US'?'Notifications':'通知');bell.setAttribute('aria-expanded','false');this.notificationButton=bell;this.statusFooter.append(el('span','spacer'),this.status,bell);this.updateNotification();this.shell.append(header,body,this.statusFooter);root.replaceChildren(this.shell);this.renderNav();this.renderMenu();
  document.addEventListener('pointerdown',event=>{if(this.notifications.open&&!this.notificationPopover?.contains(event.target as Node)&&!this.notificationButton?.contains(event.target as Node))this.closeNotifications();if(this.menubar.isOpen&&!this.menuBar.contains(event.target as Node))this.menubar.close()});
  document.addEventListener('keydown',event=>{if(event.isComposing||event.defaultPrevented)return;if(event.key==='Escape'&&this.notifications.open){event.preventDefault();this.closeNotifications();this.notificationButton?.focus();return}if(event.key==='Escape'&&this.menubar.isOpen){event.preventDefault();this.menubar.close(true)}});
 }
 private glyph(name:string){const image=el('img','browser-glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 private renderMenu(){this.menubar.update(this.locale)}
 private openSettings(){
  if(this.settingsDialog?.open){this.settingsDialog.focus();return}
  const dialog=el('dialog','browser-settings-dialog');dialog.setAttribute('aria-label','Agent 配置');
  const heading=el('div','browser-settings-title');heading.append(el('span','','Agent 配置'),el('span','spacer'));
  const close=button('',()=>dialog.close(),'browser-settings-close');close.setAttribute('aria-label','关闭');close.append(this.glyph('close'));heading.append(close);
  const mount=el('div','browser-settings-mount');dialog.append(heading,mount);this.shell.append(dialog);this.settingsDialog=dialog;
  // Browser preview is not a trusted owner transport. Mount the shared
  // unavailable presentation until a real capability and read adapter exist.
  const settings=new AgentSettingsView(mount);settings.clear();
  dialog.addEventListener('close',()=>{settings.clear();dialog.remove();if(this.settingsDialog===dialog)this.settingsDialog=undefined},{once:true});
  dialog.showModal();
 }
 private renderNav(){
  this.shell.dataset.mode=this.mode??'library';this.nav.replaceChildren();this.nav.setAttribute('aria-label','工作台');
  for(const [mode,label] of [['library',this.locale==='en-US'?'Library':'文献'],['research',this.locale==='en-US'?'Research':'研究']] as const){
   const b=button('',()=>void this.switchMode(mode),'browser-nav-item');b.append(this.glyph(mode));b.title=label;b.setAttribute('aria-label',label);b.classList.toggle('active',mode===this.mode);b.setAttribute('aria-current',mode===this.mode?'page':'false');this.nav.append(b);
  }
 }
 private current(controller:AbortController){return this.active===controller&&!controller.signal.aborted}
 private showError(category:ReturnType<typeof previewErrorCategory>,source:Mode|'workbench'){
  this.notifications.record(category,source,Date.now());this.renderTransient();this.updateNotification();
 }
 private resetError(){this.notifications.dismissTransient();this.renderTransient()}
 private renderTransient(){
  window.clearTimeout(this.notificationTimer);
  const entry=this.notifications.transient(Date.now());this.status.hidden=!entry;
  this.status.textContent=entry?notificationText(entry,this.locale):'';
  if(entry){this.status.dataset.severity=entry.severity;this.notificationTimer=window.setTimeout(()=>this.renderTransient(),entry.severity==='error'?20_000:8_000)}
 }
 private updateNotification(){
  const bell=this.notificationButton;if(!bell)return;
  bell.dataset.severity=this.notifications.badge;bell.setAttribute('aria-expanded',String(this.notifications.open));
  const icon=this.notifications.muted?'bell-off':'bell';if(bell.dataset.icon!==icon){bell.dataset.icon=icon;bell.replaceChildren(this.glyph(icon))}
  if(this.notifications.open)this.renderNotificationHistory();
 }
 private closeNotifications(){
  this.notifications.hide();this.notificationPopover?.remove();this.notificationPopover=undefined;this.updateNotification();
 }
 private toggleNotifications(){
  if(this.notifications.open){this.closeNotifications();return}
  this.notifications.show();this.renderTransient();this.updateNotification();
 }
 private renderNotificationHistory(){
  const n=this.notifications,isEn=this.locale==='en-US';const t=(zh:string,en:string)=>isEn?en:zh;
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
    const index=Array.from(pop.querySelectorAll('[data-notification-action="remove"]')).indexOf(active),id=Number(active.dataset.notificationRow);
    if(index>=0&&Number.isSafeInteger(id)&&id>0)focused={action,id,index};
   }
  }
  const header=el('div','browser-notification-header');header.append(this.glyph('bell'),el('span','browser-notification-title',t('通知','Notifications')+' ('+n.history.length+')'));
  const action=(kind:NotificationFocus['action'],glyph:string,label:string,doIt:()=>void)=>{const b=button('',doIt,'browser-notification-action');b.dataset.notificationAction=kind;b.title=label;b.setAttribute('aria-label',label);b.append(this.glyph(glyph));return b};
  const mute=action('mute','bell-off',n.muted?t('恢复通知','Unmute notifications'):t('不通知','Mute notifications'),()=>{n.toggleMuted();this.renderTransient();this.updateNotification()});mute.setAttribute('aria-pressed',String(n.muted));
  const clear=action('clear','trash',t('清除全部通知','Clear all notifications'),()=>{n.clear();this.renderTransient();this.updateNotification()});clear.disabled=n.history.length===0;
  header.append(mute,clear,action('close','close',t('关闭通知记录','Close notification history'),()=>{this.closeNotifications();this.notificationButton?.focus()}));
  const list=el('div','browser-notification-list');
  if(!n.history.length)list.append(el('span','browser-notification-empty',t('暂无通知','No notifications')));
  for(const entry of n.history){
   const row=el('div','browser-notification-row'),dot=el('span','browser-notification-severity');dot.dataset.severity=entry.severity;dot.setAttribute('aria-hidden','true');
   const details=el('div','browser-notification-details'),meta=el('div','browser-notification-meta'),date=new Date(entry.time);
   meta.append(el('span','',notificationSource(entry.source,this.locale)),el('time','',date.toLocaleString(this.locale,{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false})));
   details.append(el('div','browser-notification-message',notificationText(entry,this.locale)),meta);
   const remove=action('remove','close',t('移除此条通知','Remove notification'),()=>{n.remove(entry.id);this.updateNotification()});remove.dataset.notificationRow=String(entry.id);row.append(dot,details,remove);list.append(row);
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
  const available=()=>body.clientWidth||document.documentElement.clientWidth;
  const measured=()=>sidebarMeasuredWidth(available(),this.sidebarWidth);
  const apply=()=>{const width=measured(),range=sidebarWidthRange(available());this.shell.style.setProperty('--browser-sidebar-width',width+'px');splitter.setAttribute('aria-valuemin',String(this.sidebarCollapsed?0:range.min));splitter.setAttribute('aria-valuemax',String(range.max));splitter.setAttribute('aria-valuenow',String(this.sidebarCollapsed?0:width))};
  const setWidth=(width:number)=>{this.sidebarWidth=sidebarMeasuredWidth(available(),width);apply()};
  const toggle=()=>{this.sidebarCollapsed=!this.sidebarCollapsed;this.shell.dataset.sidebarCollapsed=String(this.sidebarCollapsed);this.sidebar.hidden=this.sidebarCollapsed;restore.setAttribute('aria-label',this.sidebarCollapsed?'展开侧栏':'折叠侧栏');restore.replaceChildren(this.glyph(this.sidebarCollapsed?'chevron-right':'chevron-down'));apply();this.syncSidebarSectionSplit()};
  const restore=button('',toggle,'browser-sidebar-fold');restore.setAttribute('aria-label','折叠侧栏');restore.append(this.glyph('chevron-down'));splitter.append(restore);apply();
  // Window resizes clamp the displayed width, not the retained preference.
  if(typeof ResizeObserver==='function')new ResizeObserver(apply).observe(body);
  splitter.onkeydown=e=>{if(e.target!==splitter)return;if(e.key==='Enter'){toggle();e.preventDefault()}else if(['ArrowLeft','ArrowRight','Home','End'].includes(e.key)){if(this.sidebarCollapsed)toggle();const range=sidebarWidthRange(available());setWidth(e.key==='Home'?range.min:e.key==='End'?range.max:measured()+(e.key==='ArrowLeft'?-16:16));e.preventDefault()}};
  let drag:{id:number;x:number;width:number}|undefined;
  splitter.onpointerdown=e=>{if(e.target!==splitter||e.button!==0||!e.isPrimary||drag)return;if(this.sidebarCollapsed)toggle();try{splitter.setPointerCapture(e.pointerId)}catch{return}drag={id:e.pointerId,x:e.clientX,width:this.sidebar.getBoundingClientRect().width};e.preventDefault()};
  splitter.onpointermove=e=>{if(drag?.id===e.pointerId)setWidth(drag.width+e.clientX-drag.x)};
  const end=(e:PointerEvent)=>{if(drag?.id===e.pointerId)drag=undefined};splitter.onpointerup=end;splitter.onpointercancel=end;splitter.onlostpointercapture=end;
 }
 private currentSidebarSectionSplit(){
  const research=this.tree.querySelector<HTMLElement>('.browser-tree-section[data-sidebar-section="research"]');
  const chats=this.tree.querySelector<HTMLElement>('.browser-tree-section[data-sidebar-section="chats"]');
  const splitter=this.tree.querySelector<HTMLElement>('.browser-tree-section-splitter');
  return research&&chats&&splitter?{research,chats,splitter}:undefined;
 }
 private finishSidebarSectionDrag(){
  const drag=this.sidebarSectionDrag;this.sidebarSectionDrag=undefined;
  if(drag&&this.tree.hasPointerCapture(drag.id))this.tree.releasePointerCapture(drag.id);
 }
 private syncSidebarSectionSplit(){
  const split=this.currentSidebarSectionSplit();
  const visible=!!split&&!this.sidebarCollapsed&&this.mode==='research'&&split.research.dataset.expanded==='true'&&split.chats.dataset.expanded==='true';
  this.tree.dataset.sectionSplit=String(visible);
  if(!split||!visible){
   if(split)split.splitter.hidden=true;
   this.finishSidebarSectionDrag();return;
  }
  split.splitter.hidden=false;
  const height=Math.max(0,this.tree.clientHeight-split.splitter.offsetHeight);
  const current=sidebarSectionSplit(height,this.sidebarResearchShare);
  this.tree.style.setProperty('--browser-research-share',String(current.fraction));
  this.tree.style.setProperty('--browser-chats-share',String(1-current.fraction));
  split.splitter.setAttribute('aria-valuemin',String(Math.round(current.min*100)));
  split.splitter.setAttribute('aria-valuemax',String(Math.round(current.max*100)));
  split.splitter.setAttribute('aria-valuenow',String(Math.round(current.fraction*100)));
 }
 private setSidebarSectionSplit(fraction:number){
  const split=this.currentSidebarSectionSplit();
  if(!split||split.splitter.hidden)return;
  const height=Math.max(0,this.tree.clientHeight-split.splitter.offsetHeight);
  if(height===0)return;
  this.sidebarResearchShare=sidebarSectionSplit(height,fraction).fraction;
  this.syncSidebarSectionSplit();
 }
 private installSidebarSectionDrag(){
  // Capture on the persistent tree, not a replaced row/handle. Existing
  // research polling may rebuild those DOM nodes during a single drag.
  this.tree.addEventListener('pointermove',event=>{
   const drag=this.sidebarSectionDrag;
   if(!drag||drag.id!==event.pointerId)return;
   const split=this.currentSidebarSectionSplit();if(!split||split.splitter.hidden)return;
   const height=this.tree.clientHeight-split.splitter.offsetHeight;
   if(height>0)this.setSidebarSectionSplit((event.clientY-this.tree.getBoundingClientRect().top-drag.offset)/height);
   event.preventDefault();
  });
  const end=(event:PointerEvent)=>{if(this.sidebarSectionDrag?.id===event.pointerId)this.finishSidebarSectionDrag();};
  for(const name of ['pointerup','pointercancel','lostpointercapture'] as const)this.tree.addEventListener(name,end);
  // Actual window resizing changes available pixels, not the retained
  // requested fraction. The observer never performs a backend read.
  if(typeof ResizeObserver==='function')new ResizeObserver(()=>this.syncSidebarSectionSplit()).observe(this.tree);
 }
 private insertSidebarSectionSplitter(chats:HTMLElement){
  const splitter=el('div','browser-tree-section-splitter');
  splitter.setAttribute('role','separator');splitter.setAttribute('aria-orientation','horizontal');
  splitter.setAttribute('aria-controls','browser-sidebar-research browser-sidebar-chats');splitter.dataset.sidebarFocus='section-splitter';
  splitter.setAttribute('aria-label',this.locale==='en-US'?'Research and conversations height':'研究与对话分区高度');splitter.tabIndex=0;
  splitter.addEventListener('pointerdown',event=>{
   if(event.target!==splitter||!event.isPrimary||event.button!==0||splitter.hidden||this.sidebarSectionDrag)return;
   try{this.tree.setPointerCapture(event.pointerId)}catch{return}
   this.sidebarSectionDrag={id:event.pointerId,offset:event.clientY-splitter.getBoundingClientRect().top};
   splitter.focus({preventScroll:true});event.preventDefault();
  });
  splitter.addEventListener('keydown',event=>{
   if(event.target!==splitter||splitter.hidden)return;
   const height=this.tree.clientHeight-splitter.offsetHeight;if(height<=0)return;
   const current=sidebarSectionSplit(height,this.sidebarResearchShare);
   if(event.key==='Home'||event.key==='End')this.setSidebarSectionSplit(event.key==='Home'?current.min:current.max);
   else if(event.key==='ArrowUp'||event.key==='ArrowDown')this.setSidebarSectionSplit(current.fraction+(event.key==='ArrowUp'?-16:16)/height);
   else return;
   event.preventDefault();
  });
  this.tree.insertBefore(splitter,chats);
 }
 private savedSelection():PreviewSelection|undefined{
  try{const raw=sessionStorage.getItem(BrowserWorkbench.selectionKey);return raw?parsePreviewSelection(JSON.parse(raw)):undefined}catch{return undefined}
 }
 private rememberSelection(){
  try{
   const actual=this.mode==='research'?(this.chatHistory?{mode:'research' as const,chatId:this.chatHistory.summary.id}:{mode:'research' as const,projectId:this.project?.id,taskId:!this.coordinatorSelected&&this.researchSnapshot?.taskId!==this.project?.id?this.researchSnapshot?.taskId:undefined,coordinatorId:this.coordinatorSelected?this.coordinatorSnapshot?.main?.conversationId:undefined}):{mode:'library' as const,itemId:this.librarySnapshot?.detail?.summary.id,...(this.resultRoot?{sealedResults:true}:{restoreToken:this.libraryPage?.restoreToken})};
   const value=parsePreviewSelection(actual);if(value)sessionStorage.setItem(BrowserWorkbench.selectionKey,JSON.stringify(value));else sessionStorage.removeItem(BrowserWorkbench.selectionKey);
  }catch{/* storage unavailable: no persistent fallback */}
 }
 async start(){
  const restore=this.savedSelection();await this.switchMode(restore?.mode??'library',restore);this.pollAssets();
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
  if(this.reloading)return;
  setTimeout(async()=>{
   try{
    if(!document.hidden&&!this.busy&&this.caps){
     const version=await this.backend.assetsVersion();if(document.hidden||this.busy)return;const prior=this.assetVersion;
     if(!prior)this.assetVersion=version;
     else if(prior.jsRevision!==version.jsRevision){this.rememberSelection();this.reloading=true;window.location.reload();return}
     else if(prior.cssRevision!==version.cssRevision){if(await this.reloadStyles(version.cssRevision))this.assetVersion=version}
    }
   }catch{/* Watch endpoint optional; existing real backend stays connected. */}
   finally{if(!this.reloading)this.pollAssets()}
  },1500);
 }
 private async work(operation:(signal:AbortSignal,controller:AbortController)=>Promise<void>){
  this.active?.abort();const c=new AbortController(),source=this.mode??'workbench';this.active=c;this.busy=true;this.resetError();
  try{await operation(c.signal,c)}catch(error){if(this.current(c)){const category=previewErrorCategory(error);console.warn('[litshop-preview]',category);this.showError(category,source)}}finally{if(this.current(c))this.busy=false}
 }
 async switchMode(mode:Mode,restore?:PreviewSelection){
  const previous=this.mode;
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.mode=mode;this.menubar.close();this.renderMenu();this.expanded=true;this.renderNav();this.rememberSidebarScroll();this.tree.replaceChildren();this.researchSidebarKey=undefined;this.syncSidebarSectionSplit();this.researchView?.applyHostMessage({version:1,type:'research.clear'});this.content.replaceChildren();
  this.librarySnapshot=undefined;this.project=undefined;this.projectSnapshot=undefined;this.coordinatorSnapshot=undefined;this.coordinatorSelected=false;this.researchSnapshot=undefined;this.handoffHistory=undefined;this.libraryPage=undefined;this.libraryResults=undefined;this.resultRoot=false;this.projectPage=undefined;this.chatPage=undefined;this.chatHistory=undefined;this.chatView=undefined;
  this.libraryView=mode==='library'?new LibraryView(this.content,{send:intent=>this.onLibraryIntent(intent)}):undefined;
  this.researchView=mode==='research'?new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)},undefined,undefined,undefined,q=>this.navigateHandoff(q),q=>this.detailHandoff(q)):undefined;
  await this.work(async(signal,c)=>{
   if(previous&&previous!==mode)await this.backend.clear(previous,signal);
   const caps=await this.backend.capabilities(signal);if(!this.current(c))return;this.caps=caps;
   if(mode==='library'){
    this.renderLibraryNavigation();
    if(restore?.mode==='library'&&restore.sealedResults&&caps.sealedResearchResultList){await this.loadResultPage(undefined,signal,c,restore.itemId);return}
    const saved=restore?.mode==='library'?restore:undefined;
    let page:LibraryPage|undefined,reset=false;
    if(saved?.restoreToken&&caps.libraryPageRestore){
     try{page=await this.backend.restoreLibrary(saved.restoreToken,signal)}catch{if(!this.current(c))return;reset=true;}
    }else if(saved?.restoreToken||saved?.sealedResults)reset=true;
    if(!page)page=await this.backend.library(signal);
    if(!this.current(c))return;this.libraryPage=page;this.publishLibrary();
    const item=saved?.sealedResults?undefined:saved?.itemId?page.items.find(x=>x.id===saved.itemId):saved?.restoreToken?undefined:page.items[0];
    if(item)await this.fetchLibraryItem(item,signal,c);
    if(this.current(c)&&(reset||saved?.itemId&&!item))this.showError('library-reload-reset','library');
   }else{
    const page=await this.backend.projects(signal);if(!this.current(c))return;this.projectPage=page;
    if(caps.independentChatRead){this.chatPage=await this.backend.independentChats(undefined,signal);if(!this.current(c))return;}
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
 private publishLibrary(detail?:LibrarySnapshot['detail'],locale:LibrarySnapshot['locale']=this.locale){
  if(!this.libraryPage||!this.libraryView)return;
  if(this.locale!==locale){this.locale=locale;document.documentElement.lang=locale;this.renderNav();this.renderMenu()}
  if(this.resultRoot&&detail&&!detail.researchResult)throw Error('Selected result no longer sealed');
  const snapshot:LibrarySnapshot={viewRevision:++this.revision,locale,mode:'list_detail',items:this.libraryPage.items,selectedItemId:detail?.summary.id,detail,canSelect:true,canSearch:!this.resultRoot&&this.caps?.libraryMetadataSearch===true,...(!this.resultRoot&&this.libraryPage.query!==undefined?{query:this.libraryPage.query}:{}),hasMore:!!this.libraryPage.nextToken,canReviewMetadata:false,...(this.resultRoot?{resultListing:true}:{pageListing:true})};
  if(!this.libraryView.applyHostMessage({version:1,type:'library.snapshot',snapshot}))throw new Error('Invalid library projection');this.librarySnapshot=snapshot;this.rememberSelection();this.renderLibraryNavigation();
 }
 private rememberSidebarScroll(){
  for(const body of this.tree.querySelectorAll<HTMLElement>('.browser-tree-section-body')){
   const key=body.dataset.sidebarSection as SidebarSection|undefined;if(key&&!body.hidden)this.sidebarScroll.set(key,body.scrollTop);
  }
 }
 private restoreSidebarScroll(){
  for(const body of this.tree.querySelectorAll<HTMLElement>('.browser-tree-section-body')){
   const key=body.dataset.sidebarSection as SidebarSection|undefined;if(key&&!body.hidden)body.scrollTop=this.sidebarScroll.get(key)??0;
  }
 }
 private sidebarSection(key:SidebarSection,label:string){
  const section=el('section','browser-tree-section');section.dataset.sidebarSection=key;
  const heading=el('div','browser-tree-section-heading'+(key==='research'?' browser-research-heading':key==='chats'?' browser-research-heading browser-chat-heading':''));
  const body=el('div','browser-tree-section-body');body.dataset.sidebarSection=key;
  body.id='browser-sidebar-'+key;body.setAttribute('role','group');body.setAttribute('aria-label',label);
  body.addEventListener('scroll',()=>this.closeRowTooltip(),{passive:true});
  const toggle=button('',()=>{
   if(!body.hidden){this.sidebarScroll.set(key,body.scrollTop);this.collapsedSidebarSections.add(key);}
   else this.collapsedSidebarSections.delete(key);
   apply();this.syncSidebarSectionSplit();if(!body.hidden)body.scrollTop=this.sidebarScroll.get(key)??0;
  },'browser-tree-section-toggle');
  toggle.setAttribute('aria-controls',body.id);toggle.dataset.sidebarFocus='section:'+key;
  const apply=()=>{
   const expanded=!this.collapsedSidebarSections.has(key);section.dataset.expanded=String(expanded);body.hidden=!expanded;
   toggle.setAttribute('aria-expanded',String(expanded));toggle.setAttribute('aria-label',label);
   toggle.replaceChildren(this.glyph(expanded?'chevron-down':'chevron-right'),el('span','browser-row-title',label));
  };
  apply();heading.append(toggle);section.append(heading,body);this.tree.append(section);return {section,heading,body};
 }
 private sidebarNode(row:HTMLElement,depth:number){
  row.classList.add('browser-tree-node');const visual=sidebarVisualDepth(depth);
  row.style.setProperty('--tree-depth',String(visual));row.dataset.treeDepth=String(depth);
  if(visual){const guides=el('span','browser-tree-guides');guides.setAttribute('aria-hidden','true');row.append(guides);}
  return row;
 }
 private sidebarLeaf(){
  const spacer=el('span','browser-tree-leaf');spacer.setAttribute('aria-hidden','true');return spacer;
 }
 private sidebarDisclosure(key:string,label:string,expanded:boolean,onToggle:()=>void){
  const toggle=button('',()=>{const focused=document.activeElement===toggle;onToggle();
   if(focused)[...this.tree.querySelectorAll<HTMLButtonElement>('[data-sidebar-disclosure]')].find(row=>row.dataset.sidebarDisclosure===key)?.focus({preventScroll:true});
  },'browser-tree-toggle');
  const action=this.locale==='en-US'?(expanded?'Collapse':'Expand'):(expanded?'折叠':'展开');
  toggle.dataset.sidebarDisclosure=key;toggle.dataset.sidebarFocus='disclosure:'+key;toggle.append(this.glyph(expanded?'chevron-down':'chevron-right'));toggle.title=action;
  toggle.setAttribute('aria-label',action+' '+label);toggle.setAttribute('aria-expanded',String(expanded));return toggle;
 }
 private renderLibraryNavigation(){
  this.rememberSidebarScroll();this.closeRowTooltip();this.tree.replaceChildren();
  const {body}=this.sidebarSection('library',this.locale==='en-US'?'Library':'文献');
  const all=button('',()=>void this.switchMode('library'),'browser-all-library');
  const allLabel=this.locale==='en-US'?'My Library':'我的文献';
  all.append(this.glyph('library'),el('span','browser-row-title',allLabel));all.setAttribute('aria-label',allLabel);
  all.classList.toggle('selected',!this.resultRoot);all.setAttribute('aria-current',this.resultRoot?'false':'page');body.append(all);
  if(this.caps?.sealedResearchResultList){
   const caption=this.locale==='en-US'?'Research results':'研究成果',root=button('',()=>void this.openResultRoot(),'browser-all-library browser-results-root');
   root.append(this.glyph('research'),el('span','browser-row-title',caption));root.classList.toggle('selected',this.resultRoot);
   root.setAttribute('aria-current',this.resultRoot?'page':'false');body.append(root);
   if(this.resultRoot&&this.libraryResults?.unverified){const count=el('small','browser-truncated',(this.locale==='en-US'?'Unverified candidates: ':'本页未核验成果：')+this.libraryResults.unverified);body.append(count)}
  }
  this.syncSidebarSectionSplit();this.restoreSidebarScroll();
 }
 private async openResultRoot(){
  if(this.mode!=='library'||!this.caps?.sealedResearchResultList)return;
  await this.work((signal,c)=>this.loadResultPage(undefined,signal,c));
 }
 private async loadOrdinaryPage(token:string|undefined,signal:AbortSignal,c:AbortController,query?:string){
  // Retire old DOM selection before the current-page authority changes.
  this.libraryPage=undefined;this.librarySnapshot=undefined;
  const focused=this.content.contains(document.activeElement);
  const searchFocused=focused&&document.activeElement?.matches('input[type=search]');
  this.libraryView?.applyHostMessage({version:1,type:'library.clear'});
  const page=await this.backend.library(signal,token,query);if(!this.current(c))return;
  this.libraryPage=page;this.publishLibrary();
  if(page.items[0])await this.fetchLibraryItem(page.items[0],signal,c);
  if(this.current(c)&&focused&&document.activeElement===document.body)this.content.querySelector<HTMLElement>(searchFocused?'input[type=search]':'button.lit-row')?.focus();
 }
 private async loadResultPage(token:string|undefined,signal:AbortSignal,c:AbortController,restoreId?:string){
  this.resultRoot=true;this.libraryResults=undefined;this.libraryPage=undefined;this.librarySnapshot=undefined;this.libraryView?.applyHostMessage({version:1,type:'library.clear'});this.renderLibraryNavigation();
  // Each bounded page replaces the current result scope. This avoids
  // accumulating an unbounded list or permitting selection from older pages.
  const page=await this.backend.sealedResults(token,signal);if(!this.current(c))return;
  this.libraryResults=page;this.libraryPage=page;this.publishLibrary();
  const item=restoreId?page.items.find(i=>i.id===restoreId):page.items[0];if(item)await this.fetchLibraryItem(item,signal,c);else if(restoreId&&this.current(c))this.showError('library-reload-reset','library');
 }
 private async fetchLibraryItem(item:LibraryItemSummary,signal:AbortSignal,c:AbortController){
  const message=await this.backend.selectItem(item,signal,this.resultRoot);if(!this.current(c))return;
  if(message.type!=='library.snapshot'||!message.snapshot.detail)throw new Error('Missing item');
  this.publishLibrary(message.snapshot.detail,message.snapshot.locale);
 }
 private onLibraryIntent(intent:LibraryIntent){
  const state=this.librarySnapshot;if(this.mode!=='library'||!state)return;
  const command=matchLibraryIntent(state,intent);
  if(command?.kind==='load_more'){const token=this.libraryPage?.nextToken,query=this.libraryPage?.query;if(token)void this.work((signal,c)=>this.resultRoot?this.loadResultPage(token,signal,c):this.loadOrdinaryPage(token,signal,c,query));return;}
  if(command?.kind==='search'){const query=command.query.trim()||undefined;void this.work((signal,c)=>this.loadOrdinaryPage(undefined,signal,c,query));return;}
  if(command?.kind!=='select_item')return;
  const item=state.items.find(x=>x.id===command.itemId&&x.revision===command.expectedRevision);if(item)void this.work((signal,c)=>this.fetchLibraryItem(item,signal,c));
 }
 private closeRowTooltip(){this.rowTooltip?.remove();this.rowTooltip=undefined}
 private bindRowTooltip(row:HTMLElement,text:string){
   row.setAttribute('aria-description',text);const show=()=>{this.closeRowTooltip();if(!row.isConnected)return;const tip=el('div','browser-row-tooltip',text);this.shell.append(tip);this.rowTooltip=tip;const r=row.getBoundingClientRect(),size=tip.getBoundingClientRect();tip.style.left=Math.max(6,Math.min(document.documentElement.clientWidth-size.width-6,r.left+12))+'px';tip.style.top=Math.max(6,Math.min(document.documentElement.clientHeight-size.height-6,r.bottom+4))+'px'};
   row.addEventListener('pointerenter',show);row.addEventListener('focus',show);for(const event of ['pointerleave','blur','pointerdown'])row.addEventListener(event,()=>this.closeRowTooltip());
 }
 private renderResearchTree(){
  const scope=this.project?JSON.stringify([this.project.id,this.project.generation]):undefined;
  if(scope!==this.taskBranchScope){this.taskBranchScope=scope;this.collapsedTaskBranches.clear();}
  if(!this.projectPage){this.researchSidebarKey=undefined;this.tree.replaceChildren();this.syncSidebarSectionSplit();return;}
  const key=researchSidebarRenderKey({locale:this.locale,caps:this.caps,page:this.projectPage,project:this.project,progress:this.projectSnapshot?.progress,coordinator:this.coordinatorSnapshot,expanded:this.expanded,collapsed:this.collapsedTaskBranches,selectedTask:this.researchSnapshot?.taskId,coordinatorSelected:this.coordinatorSelected,chatPage:this.chatPage,selectedChat:this.chatHistory?.summary.id});
  // Same exact presentation: keep the real pressed/hovered/focused DOM
  // node through ordinary poll ticks. No prior read permit is extended.
  if(this.researchSidebarKey===key&&this.tree.querySelector('.browser-tree-section[data-sidebar-section="research"]'))return;
  this.researchSidebarKey=key;
  this.rememberSidebarScroll();this.closeRowTooltip();
  const focused=this.tree.contains(document.activeElement)?(document.activeElement as HTMLElement).dataset.sidebarFocus:undefined;
  this.tree.replaceChildren();
  const {body:research}=this.sidebarSection('research',this.locale==='en-US'?'Research':'研究');
  const projectRows=this.projectPage.projects;
  for(const p of projectRows){
   const active=p.id===this.project?.id&&p.generation===this.project?.generation;const expanded=active&&this.expanded;
   const row=this.sidebarNode(el('div','browser-project-row'),0);row.classList.toggle('selected',active);
   if(this.caps?.researchProgress){
    row.append(this.sidebarDisclosure('project:'+p.id+':'+p.generation,p.name,expanded,()=>{
     if(active){this.expanded=!this.expanded;this.renderResearchTree()}else void this.selectProject(p);
    }));
   }else row.append(this.sidebarLeaf());
   const item=this.caps?.researchProgress?button('',()=>void this.selectProject(p),'browser-tree-row'):el('div','browser-tree-row static');
   item.setAttribute('aria-label',p.name);item.setAttribute('aria-current',active?'page':'false');item.dataset.sidebarFocus='project:'+p.id+':'+p.generation;
   item.append(this.glyph('research'),el('span','browser-row-title',p.name));
   if(active&&this.projectSnapshot?.progress){const counts=this.projectSnapshot.progress.taskCounts;item.append(el('small','browser-count',counts.done+'/'+counts.total))}row.append(item);research.append(row);
   const main=this.coordinatorSnapshot?.projectId===p.id&&this.coordinatorSnapshot.generation===p.generation?this.coordinatorSnapshot.main:undefined;
   if(expanded&&main){
    const group=this.sidebarNode(el('div','browser-task-tree-node'),1);group.append(this.sidebarLeaf());
    const entry=button('',()=>void this.selectCoordinator(p),'browser-tree-row task coordinator');
    entry.setAttribute('aria-label',main.title??main.name);entry.dataset.sidebarFocus='coordinator:'+p.id+':'+p.generation+':'+main.conversationId;entry.append(this.glyph('agent-coordinator'),el('span','browser-row-title',main.title??main.name),el('small','browser-count',main.todoCounts.done+'/'+main.todoCounts.total));
    group.classList.toggle('selected',this.coordinatorSelected);entry.classList.toggle('selected',this.coordinatorSelected);entry.setAttribute('aria-current',this.coordinatorSelected?'page':'false');group.append(entry);research.append(group);
   }
   if(expanded&&this.projectSnapshot?.progress?.tasks){
    const tasks=this.projectSnapshot.progress.tasks;
    for(const projected of projectSidebarTaskRows(tasks,this.collapsedTaskBranches)){
     const task=projected.task,display=taskDisplayTitle(task.title,task.permanentTitle);
     const group=this.sidebarNode(el('div','browser-task-tree-node'),projected.depth+1);
     if(projected.hasChildren)group.append(this.sidebarDisclosure('task:'+p.id+':'+p.generation+':'+task.id,display,projected.expanded,()=>{
      if(projected.expanded)this.collapsedTaskBranches.add(task.id);else this.collapsedTaskBranches.delete(task.id);
      this.renderResearchTree();
     }));else group.append(this.sidebarLeaf());
     const item=this.projectSnapshot.progress?.canSelectTask?button('',()=>void this.selectTask(p,task.id),'browser-tree-row task'):el('div','browser-tree-row task static');
     item.setAttribute('aria-label',display);item.dataset.sidebarFocus='task:'+p.id+':'+p.generation+':'+task.id;if(display!==task.title)this.bindRowTooltip(item,'原始任务：'+task.title);
     const selected=!this.coordinatorSelected&&this.researchSnapshot?.taskId===task.id;
     group.classList.toggle('selected',selected);item.classList.toggle('selected',selected);item.setAttribute('aria-current',selected?'page':'false');
     // Role is drawn only from independently recorded actual actor data.
     const role=task.actualAgent?.role??task.assignedRole?.role;item.append(this.glyph(role?'agent-'+role:'list'));if(!task.actualAgent?.role&&task.assignedRole)item.setAttribute('aria-description','已分派 '+task.assignedRole.name);
     item.dataset.taskStatus=task.status;
     item.append(el('span','browser-row-title',display),el('small','browser-count',task.todoCounts.done+'/'+task.todoCounts.total));group.append(item);research.append(group);
    }
    if(this.projectSnapshot.progress.hasMoreTasks){const note=el('small','browser-truncated','…');note.title='仅显示已加载任务';research.append(note)}
   }
  }
  if(this.projectPage.hasMore){const note=el('small','browser-truncated','…');note.title='仅显示已加载研究';research.append(note)}
  if(this.caps?.independentChatRead&&this.chatPage){
   const {section,heading:title,body:chats}=this.sidebarSection('chats',this.locale==='en-US'?'Chats':'对话');
   this.insertSidebarSectionSplitter(section);
   if(this.caps.independentChatCreate){const add=button('',()=>void this.createChat(),'browser-tree-toggle');add.append(this.glyph('add'));add.title=this.locale==='en-US'?'New conversation':'新建对话';add.setAttribute('aria-label',add.title);add.dataset.sidebarFocus='new-chat';title.append(add);}
   for(const chat of this.chatPage.chats){const label=chat.title||(this.locale==='en-US'?'New conversation':'新对话');
    const row=button('',()=>void this.selectChat(chat),'browser-tree-row task browser-chat-row');row.append(this.glyph('chat'),el('span','browser-row-title',label));
    const selected=this.chatHistory?.summary.id===chat.id;row.classList.toggle('selected',selected);row.setAttribute('aria-current',selected?'page':'false');row.setAttribute('aria-label',label);row.dataset.sidebarFocus='chat:'+chat.id;chats.append(row);
   }
   if(this.chatPage.hasMore){if(this.chatPage.nextBefore){const more=button(this.locale==='en-US'?'More conversations':'更多对话',()=>void this.loadMoreChats(),'browser-more-chats ghost');more.dataset.sidebarFocus='more-chats';chats.append(more);}
    else chats.append(el('small','browser-truncated',this.locale==='en-US'?'More conversations exist':'还有更多记录'));}
  }
  this.syncSidebarSectionSplit();this.restoreSidebarScroll();
  const restored=focused&&[...this.tree.querySelectorAll<HTMLElement>('[data-sidebar-focus]')].find(el=>el.dataset.sidebarFocus===focused);
  if(restored&&!restored.closest('[hidden]')&&!(restored instanceof HTMLButtonElement&&restored.disabled)&&restored.getClientRects().length)restored.focus({preventScroll:true});
 }
 private async loadIndependentChat(row:IndependentChatSummary,signal:AbortSignal,c:AbortController){
  const page=await this.backend.independentHistory(row,undefined,signal);if(!this.current(c))return;
  // All scope changes happen only after the new exact history is verified.
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.researchView?.applyHostMessage({version:1,type:'research.clear'});this.researchView=undefined;
  this.project=undefined;this.projectSnapshot=undefined;this.coordinatorSnapshot=undefined;this.coordinatorSelected=false;this.researchSnapshot=undefined;this.handoffHistory=undefined;
  this.chatHistory=appendStandaloneHistory(undefined,page);
  this.chatView=new IndependentChatView(this.content,this.locale,{more:()=>void this.loadMoreHistory(),refresh:()=>void this.refreshChat()});
  this.chatView.render(this.chatHistory);this.renderResearchTree();this.rememberSelection();
 }
 private async selectChat(row:IndependentChatSummary){
  if(this.mode!=='research'||!this.caps?.independentChatRead||!this.chatPage?.chats.some(r=>r.id===row.id&&r.revision===row.revision))return;
  this.stopBoardPoll();await this.work((signal,c)=>this.loadIndependentChat(row,signal,c));
 }
 private async loadMoreChats(){
  const cursor=this.chatPage?.nextBefore;if(this.mode!=='research'||!cursor)return;
  await this.work(async(signal,c)=>{const page=await this.backend.independentChats(cursor,signal);if(!this.current(c)||!this.chatPage)return;const chats=[...this.chatPage.chats,...page.chats];if(new Set(chats.map(r=>r.id)).size!==chats.length||chats.length>256)throw Error('Invalid conversation page');this.chatPage={...page,chats};this.renderResearchTree()});
 }
 private async loadMoreHistory(){
  const history=this.chatHistory;if(!history?.next||!this.chatView)return;
  await this.work(async(signal,c)=>{const page=await this.backend.independentHistory(history.summary,history.next,signal);if(!this.current(c)||this.chatHistory!==history)return;this.chatHistory=appendStandaloneHistory(history,page);this.chatView?.render(this.chatHistory,true)});
 }
 private async refreshChat(){
  const id=this.chatHistory?.summary.id;if(!id)return;
  await this.work(async(signal,c)=>{
   let page=await this.backend.independentChats(undefined,signal);if(!this.current(c))return;const all=[...page.chats];
   while(!all.some(r=>r.id===id)&&page.nextBefore&&all.length<256){page=await this.backend.independentChats(page.nextBefore,signal);if(!this.current(c))return;all.push(...page.chats);}
   this.chatPage={...page,chats:all};const row=all.find(r=>r.id===id);if(!row)throw Error('Conversation no longer available');await this.loadIndependentChat(row,signal,c);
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
  this.chatHistory=undefined;this.chatView=undefined;this.content.replaceChildren();
  this.researchView=new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)},undefined,undefined,undefined,q=>this.navigateHandoff(q),q=>this.detailHandoff(q));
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
  if(this.busy||document.hidden){this.scheduleBoardPoll();return}const id=this.project.id,c=new AbortController();this.boardPoll=c;const signal=c.signal,valid=()=>this.boardPoll===c&&!signal.aborted&&this.mode==='research'&&this.project?.id===id&&!!this.researchBoard;
  try{const page=await this.backend.projects(signal);if(!valid())return;const p=page.projects.find(row=>row.id===id);if(!p)return;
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
 private async selectCoordinator(project:ResearchProject){
   const main=this.coordinatorSnapshot?.main;if(!main||this.project?.id!==project.id||this.coordinatorSnapshot?.projectId!==project.id)return;
   const expected=main.conversationId;this.stopBoardPoll();
   await this.work(async(signal,c)=>{const scoped=await this.backend.selectProject(project,signal);if(!this.current(c))return;this.projectSnapshot=scoped;await this.loadCoordinator(project,scoped,signal);if(!this.current(c))return;
    if(this.coordinatorSnapshot?.main?.conversationId!==expected){this.publishResearch(scoped);return}const history=await this.loadCoordinatorHistory(project,scoped,signal);if(!this.current(c))return;this.activateCoordinator(project,expected,history);await this.loadCoordinatorHandoffs(signal,c);
   });
 }
 private async selectProject(project:ResearchProject){
  if(this.mode!=='research'||!this.caps?.researchProgress||!this.projectPage?.projects.some(p=>p.id===project.id&&p.generation===project.generation))return;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   const snapshot=await this.backend.selectProject(project,signal);if(!this.current(c))return;
   this.leaveIndependent();this.project=project;this.expanded=true;this.projectSnapshot=snapshot;await this.loadCoordinator(project,snapshot,signal);if(!this.current(c))return;this.publishResearch(snapshot,true);
  });
 }
 private async selectTask(project:ResearchProject,taskId:string){
  if(this.mode!=='research'||!this.caps?.researchProgress||project.id!==this.project?.id||!this.projectSnapshot?.progress?.canSelectTask||!this.projectSnapshot.progress.tasks?.some(task=>task.id===taskId))return;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   // Always reopen exact project scope: a polling read can otherwise have
   // replaced the held view just before the user's real task selection.
   const scoped=await this.backend.selectProject(project,signal);
   if(!this.current(c))return;this.projectSnapshot=scoped;await this.loadCoordinator(project,scoped,signal);if(!this.current(c))return;
   const selected=await this.backend.selectTask(project,scoped,taskId,signal);if(!this.current(c))return;
   this.projectSnapshot=scoped;this.publishResearch(selected);await this.loadTaskHistory(project,selected,signal,c);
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
  const history=this.handoffHistory,q=history&&matchHandoffDetail(history,query);if(!history||!q||this.busy)return;
  try{const d=await this.backend.handoffDetail(history,q,this.active?.signal);if(this.handoffHistory===history)return d}catch{/* unavailable */}
 }
 private onResearchIntent(intent:CommandEnvelope){
  if(this.mode!=='research'||!this.project||!this.projectSnapshot||this.researchSnapshot!==this.projectSnapshot||intent.type!=='research.intent'||intent.version!==1||intent.projectId!==this.project.id||intent.taskId!==this.project.id||intent.expectedRevision!==this.projectSnapshot.revision||intent.command.kind!=='select_task')return;
  void this.selectTask(this.project,intent.command.taskId);
 }
}
const root=document.getElementById('browser-root');
if(root){const workbench=new BrowserWorkbench(root,new BrowserReadHost());void workbench.start()}
