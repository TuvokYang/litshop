// Actual development browser frontend. No fixtures, no VS Code APIs; native
// server translates fixed read-only same-origin HTTP into the real litshopd RPC.
import {LibraryView} from './library-view.js';
import {matchLibraryIntent,type LibrarySnapshot,type LibraryIntent,type LibraryItemSummary} from './library-contracts.js';
import {ResearchView} from './research-view.js';
import {ResearchBoardShell,projectBoardProjection} from './research-board-shell.js';
import {createBoardGraphMount} from './research-board-graph.js';
import {layoutTopologyForViewport,topologyFitScale} from './topology-layout.js';
import {createBoardTrackMount,projectBoardEvents,type BoardStreamRecord} from './research-board-events.js';
import type {CommandEnvelope,ResearchSnapshot} from './contracts.js';
import {BrowserReadHost,previewErrorCategory,parsePreviewSelection,refreshedStylesheet,type AssetsVersion,type PreviewSelection,type BrowserCapabilities,type LibraryPage,type ProjectPage,type ResearchProject} from './browser-host.js';
type Mode='library'|'research';
// Exact native desktop_app_menu order and full i18n labels; no invented
// command labels. Only the currently wired read-only navigation can execute.
type MenuEntry={zh:string;en:string;action?:'library'|'research'|'inspector'};
type Menu={zh:string;en:string;entries:MenuEntry[]};
const menus:Menu[]=[
 {zh:'文件',en:'File',entries:[{zh:'新建文献',en:'New literature item'},{zh:'导入文献包…',en:'Import literature package…'},{zh:'导出文献包…',en:'Export literature package…'},{zh:'从 Zotero 导入…',en:'Import from Zotero…'},{zh:'文献库配置',en:'Library configuration'}]},
 {zh:'编辑',en:'Edit',entries:[{zh:'查找',en:'Find'},{zh:'高级搜索',en:'Advanced search'},{zh:'批量编辑',en:'Batch edit'},{zh:'重复文献',en:'Find duplicate literature'},{zh:'设置',en:'Settings'}]},
 {zh:'视图',en:'View',entries:[{zh:'文献库',en:'Library',action:'library'},{zh:'研究成果',en:'Research results'},{zh:'显示 / 隐藏右侧栏',en:'Toggle inspector',action:'inspector'},{zh:'更多 / 默认列',en:'More / default columns'},{zh:'显示 / 隐藏阅读导航',en:'Toggle reader navigation'}]},
 {zh:'工具',en:'Tools',entries:[{zh:'同步',en:'Synchronization'},{zh:'备份与恢复',en:'Backup and recovery'},{zh:'插件',en:'Plugins'},{zh:'MCP 授权',en:'MCP authorization'},{zh:'MCP 连接',en:'MCP Connections'},{zh:'引用',en:'Citations'},{zh:'文献获取',en:'Literature capture'},{zh:'研究工作台',en:'Research workspace',action:'research'},{zh:'打开浮动 Agent 对话',en:'Open floating Agent chat'},{zh:'Agent 配置',en:'Agent settings'},{zh:'高级操作',en:'Advanced operations'}]},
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
 private openMenu?:number;
 private locale:'zh-CN'|'en-US'=document.documentElement.lang.startsWith('en')?'en-US':'zh-CN';
 private inspectorVisible=true;
 private nav=el('nav','browser-nav');
 private sidebar=el('aside','browser-sidebar');
 private tree=el('div','browser-tree');
 private expanded=true;
 private content=el('main','browser-content');
 private status=el('div','browser-status');
 private libraryView?:LibraryView;
 private researchView?:ResearchView;
 private researchBoard?:ResearchBoardShell<BoardStreamRecord>;
 private boardScope?:{projectId:string;generation:string;cursor:string;baseline:boolean;entrance:boolean};
 private boardTimer?:number;
 private boardPoll?:AbortController;
 private libraryPage?:LibraryPage;
 private librarySnapshot?:LibrarySnapshot;
 private projectPage?:ProjectPage;
 private project?:ResearchProject;
 private projectSnapshot?:ResearchSnapshot;
 private researchSnapshot?:ResearchSnapshot;
 private revision=0;
 private busy=false;
 private assetVersion?:AssetsVersion;
 private reloading=false;
 private static readonly selectionKey='litshop-preview-selection-v1';
 constructor(root:HTMLElement,private readonly backend:BrowserReadHost){
  const header=el('header','browser-header');const mark=el('div','browser-mark');mark.append(this.glyph('app-mark'));header.append(mark,this.menuBar);this.menuBar.setAttribute('role','menubar');
  this.status.setAttribute('role','status');this.status.hidden=true;
  const surface=el('div','browser-surface');surface.append(this.status,this.content);this.sidebar.append(this.tree);const body=el('div','browser-workbench-body');body.append(this.nav,this.sidebar,surface);
  this.shell.append(header,body);root.replaceChildren(this.shell);this.renderNav();this.renderMenu();
  document.addEventListener('pointerdown',event=>{if(this.openMenu!==undefined&&!this.menuBar.contains(event.target as Node)){this.openMenu=undefined;this.renderMenu()}});
  document.addEventListener('keydown',event=>{if(event.key==='Escape'&&this.openMenu!==undefined){event.preventDefault();const index=this.openMenu;this.openMenu=undefined;this.renderMenu();this.menuBar.querySelectorAll<HTMLButtonElement>('.menu-trigger')[index]?.focus()}});
 }
 private glyph(name:string){const image=el('img','browser-glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 private renderMenu(){
  this.menuBar.replaceChildren();const label=(entry:{zh:string;en:string})=>this.locale==='en-US'?entry.en:entry.zh;
  menus.forEach((menu,index)=>{
   const drop=el('div','dropdown');const trigger=button(label(menu),()=>{this.openMenu=this.openMenu===index?undefined:index;this.renderMenu()},'ghost menu-trigger');
   trigger.setAttribute('aria-haspopup','menu');trigger.setAttribute('aria-expanded',String(this.openMenu===index));trigger.setAttribute('role','menuitem');drop.append(trigger);
   if(this.openMenu===index){const popup=el('div','popup');popup.setAttribute('role','menu');
    for(const entry of menu.entries){const action=entry.action;const item=button(label(entry),()=>{
     this.openMenu=undefined;this.renderMenu();
     if(action==='library'||action==='research')void this.switchMode(action);
     else if(action==='inspector'){this.inspectorVisible=!this.inspectorVisible;this.shell.dataset.inspector=String(this.inspectorVisible)}
    },'ghost');item.setAttribute('role','menuitem');item.disabled=!action||(action==='inspector'&&this.mode!=='library');popup.append(item)}
    popup.onkeydown=e=>{if(e.key!=='ArrowDown'&&e.key!=='ArrowUp')return;e.preventDefault();const options=[...popup.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];const current=options.indexOf(document.activeElement as HTMLButtonElement);if(options.length)options[(current+(e.key==='ArrowDown'?1:options.length-1))%options.length]?.focus()};
    drop.append(popup);
   }this.menuBar.append(drop);
  });
 }
 private renderNav(){
  this.shell.dataset.mode=this.mode??'library';this.nav.replaceChildren();this.nav.setAttribute('aria-label','工作台');
  for(const [mode,label] of [['library',this.locale==='en-US'?'Library':'文献'],['research',this.locale==='en-US'?'Research':'研究']] as const){
   const b=button('',()=>void this.switchMode(mode),'browser-nav-item');b.append(this.glyph(mode));b.title=label;b.setAttribute('aria-label',label);b.classList.toggle('active',mode===this.mode);b.setAttribute('aria-current',mode===this.mode?'page':'false');this.nav.append(b);
  }
 }
 private current(controller:AbortController){return this.active===controller&&!controller.signal.aborted}
 private showError(){this.status.textContent='连接失败';this.status.hidden=false}
 private resetError(){this.status.hidden=true;this.status.textContent=''}
 private savedSelection():PreviewSelection|undefined{
  try{const raw=sessionStorage.getItem(BrowserWorkbench.selectionKey);return raw?parsePreviewSelection(JSON.parse(raw)):undefined}catch{return undefined}
 }
 private rememberSelection(){
  try{
   const actual=this.mode==='research'?{mode:'research' as const,projectId:this.project?.id,taskId:this.researchSnapshot?.taskId!==this.project?.id?this.researchSnapshot?.taskId:undefined}:{mode:'library' as const,itemId:this.librarySnapshot?.detail?.summary.id};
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
  this.active?.abort();const c=new AbortController();this.active=c;this.busy=true;this.resetError();
  try{await operation(c.signal,c)}catch(error){if(this.current(c)){console.warn('[litshop-preview]',previewErrorCategory(error));this.showError()}}finally{if(this.current(c))this.busy=false}
 }
 async switchMode(mode:Mode,restore?:PreviewSelection){
  const previous=this.mode;
  this.stopBoardPoll();this.researchBoard?.dispose();this.researchBoard=undefined;this.boardScope=undefined;
  this.mode=mode;this.openMenu=undefined;this.renderMenu();this.expanded=true;this.renderNav();this.tree.replaceChildren();this.content.replaceChildren();
  this.librarySnapshot=undefined;this.project=undefined;this.projectSnapshot=undefined;this.researchSnapshot=undefined;this.libraryPage=undefined;this.projectPage=undefined;
  this.libraryView=mode==='library'?new LibraryView(this.content,{send:intent=>this.onLibraryIntent(intent)}):undefined;
  this.researchView=mode==='research'?new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)}):undefined;
  await this.work(async(signal,c)=>{
   if(previous&&previous!==mode)await this.backend.clear(previous,signal);
   const caps=await this.backend.capabilities(signal);if(!this.current(c))return;this.caps=caps;
   if(mode==='library'){
    const page=await this.backend.library(signal);if(!this.current(c))return;this.libraryPage=page;this.publishLibrary();
    const item=restore?.mode==='library'&&restore.itemId?page.items.find(x=>x.id===restore.itemId):page.items[0];
    if(item)await this.fetchLibraryItem(item,signal,c);
   }else{
    const page=await this.backend.projects(signal);if(!this.current(c))return;this.projectPage=page;this.renderResearchTree();
    const selected=restore?.mode==='research'&&restore.projectId&&caps.researchProgress?page.projects.find(p=>p.id===restore.projectId):undefined;
    if(selected){const scoped=await this.backend.selectProject(selected,signal);if(!this.current(c))return;
     this.project=selected;this.projectSnapshot=scoped;this.publishResearch(scoped);
     if(restore?.mode==='research'&&restore.taskId&&scoped.progress?.canSelectTask&&scoped.progress.tasks?.some(t=>t.id===restore.taskId)){
      const task=await this.backend.selectTask(selected,scoped,restore.taskId,signal);if(!this.current(c))return;this.publishResearch(task);
     }
    }else this.rememberSelection();
   }
  });
 }
 private publishLibrary(detail?:LibrarySnapshot['detail'],locale:LibrarySnapshot['locale']='zh-CN'){
  if(!this.libraryPage||!this.libraryView)return;
  if(this.locale!==locale){this.locale=locale;document.documentElement.lang=locale;this.renderNav();this.renderMenu()}
  const snapshot:LibrarySnapshot={viewRevision:++this.revision,locale,mode:'list_detail',items:this.libraryPage.items,selectedItemId:detail?.summary.id,detail,canSelect:true,canSearch:false,hasMore:false,canReviewMetadata:false};
  if(!this.libraryView.applyHostMessage({version:1,type:'library.snapshot',snapshot}))throw new Error('Invalid library projection');this.librarySnapshot=snapshot;this.rememberSelection();
  // The bridge exposes the first bounded page only; don't pretend there is a
  // working next-page operation. Indicate additional records without a button.
  this.tree.replaceChildren();const all=button(this.locale==='en-US'?'My Library':'我的文献',()=>void this.switchMode('library'),'browser-all-library');all.classList.add('selected');this.tree.append(all);
  if(this.libraryPage.hasMore){const note=el('small','browser-truncated','…');note.title='仅显示已加载文献';this.tree.append(note)}
 }
 private async fetchLibraryItem(item:LibraryItemSummary,signal:AbortSignal,c:AbortController){
  const message=await this.backend.selectItem(item,signal);if(!this.current(c))return;
  if(message.type!=='library.snapshot'||!message.snapshot.detail)throw new Error('Missing item');
  this.publishLibrary(message.snapshot.detail,message.snapshot.locale);
 }
 private onLibraryIntent(intent:LibraryIntent){
  const state=this.librarySnapshot;if(this.mode!=='library'||!state)return;
  const command=matchLibraryIntent(state,intent);if(command?.kind!=='select_item')return;
  const item=state.items.find(x=>x.id===command.itemId&&x.revision===command.expectedRevision);if(item)void this.work((signal,c)=>this.fetchLibraryItem(item,signal,c));
 }
 private renderResearchTree(){
  this.tree.replaceChildren();if(!this.projectPage)return;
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
   item.title=p.name;item.append(this.glyph('folder'),el('span','browser-row-title',p.name));
   if(active&&this.projectSnapshot?.progress){const counts=this.projectSnapshot.progress.taskCounts;item.append(el('small','browser-count',counts.done+'/'+counts.total))}row.append(item);this.tree.append(row);
   if(expanded&&this.projectSnapshot?.progress?.tasks){
    const tasks=this.projectSnapshot.progress.tasks,ids=new Map(tasks.map(t=>[t.id,t]));const emitted=new Set<string>();
    const emit=(id:string,depth:number)=>{const task=ids.get(id);if(!task||emitted.has(id))return;emitted.add(id);
     const item=this.projectSnapshot?.progress?.canSelectTask?button('',()=>void this.selectTask(p,task.id),'browser-tree-row task'):el('div','browser-tree-row task static');
     item.style.paddingInlineStart=(16+Math.min(depth,6)*10)+'px';item.title=task.title;item.classList.toggle('selected',this.researchSnapshot?.taskId===task.id);
     const status=el('span','browser-task-status status-'+task.status);status.title=task.status;item.append(status);
     if(task.actualAgent?.role)item.append(this.glyph('agent-'+task.actualAgent.role));
     item.append(el('span','browser-row-title',task.title),el('small','browser-count',task.todoCounts.done+'/'+task.todoCounts.total));this.tree.append(item);
     for(const child of tasks)if(child.parentId===id)emit(child.id,depth+1);
    };
    for(const task of tasks)if(!task.parentId||!ids.has(task.parentId))emit(task.id,0);for(const task of tasks)emit(task.id,0);
    if(this.projectSnapshot.progress.hasMoreTasks){const note=el('small','browser-truncated','…');note.title='仅显示已加载任务';this.tree.append(note)}
   }
  }
  if(this.projectPage.hasMore){const note=el('small','browser-truncated','…');note.title='仅显示已加载研究';this.tree.append(note)}
 }
 private publishResearch(snapshot:ResearchSnapshot,animateArchive=false){
  if(!this.researchView)return;
  // Project rows open the actual dependency board. Individual task selection
  // still uses the original verified task projection and existing ResearchView.
  const project=this.project,board=project?projectBoardProjection(project,snapshot):undefined;
  if(project&&board){
   const same=this.researchBoard&&this.boardScope?.projectId===board.projectId&&this.boardScope.generation===board.generation;
   if(same&&this.researchBoard!.update(board)){/* exact same journal scope; retain visual queue and graph coordinates */}
   else{this.researchBoard?.dispose();this.researchView.applyHostMessage({version:1,type:'research.clear'});
    const mount=createBoardGraphMount({layout:(input,viewport)=>layoutTopologyForViewport(input,viewport),fit:topologyFitScale},()=>this.locale);
    // Capability absence is real. Do not derive a fake event timeline from
    // current-state project tasks/checklists or create an inferred Coordinator.
    const track=this.caps?.researchProgressEvents===true?createBoardTrackMount(()=>this.researchBoard?.graph,()=>this.locale):undefined;
    this.researchBoard=new ResearchBoardShell(this.content,board,mount,track,id=>{const p=this.project;if(p)void this.selectTask(p,id)});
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
   const scoped=await this.backend.selectProject(p,signal);if(!valid())return;this.project=p;this.projectPage=page;this.projectSnapshot=scoped;this.publishResearch(scoped);if(!valid()||!this.boardScope)return;
   const scope=this.boardScope,graph=projectBoardProjection(p,scoped);if(!graph)return;const batch=await this.backend.boardEvents(p,scoped,scope.cursor,signal);if(!valid()||scope!==this.boardScope)return;const records=projectBoardEvents(batch,graph,this.locale);if(!records)return;
   const shell=this.researchBoard!;
   if(!scope.baseline||batch.historyGap){await shell.baseline(records,scope.entrance&&!batch.historyGap);scope.baseline=true;scope.entrance=false}
   else for(const record of records){if(!valid()||scope!==this.boardScope)return;await shell.append(record,record.id)}
   if(valid()&&scope===this.boardScope)scope.cursor=batch.highWaterSequence;
  }catch{/* Stale/failed view requires a new non-animated baseline; no replay. */if(valid()&&this.boardScope){this.boardScope.cursor='0';this.boardScope.baseline=false;this.boardScope.entrance=false}}
  finally{if(this.boardPoll===c){this.boardPoll=undefined;this.scheduleBoardPoll()}}
 }
 private async selectProject(project:ResearchProject){
  if(this.mode!=='research'||!this.caps?.researchProgress||!this.projectPage?.projects.some(p=>p.id===project.id&&p.generation===project.generation))return;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   const snapshot=await this.backend.selectProject(project,signal);if(!this.current(c))return;
   this.project=project;this.expanded=true;this.projectSnapshot=snapshot;this.publishResearch(snapshot,true);
  });
 }
 private async selectTask(project:ResearchProject,taskId:string){
  if(this.mode!=='research'||!this.caps?.researchProgress||project.id!==this.project?.id||!this.projectSnapshot?.progress?.canSelectTask||!this.projectSnapshot.progress.tasks?.some(task=>task.id===taskId))return;
  this.stopBoardPoll();await this.work(async(signal,c)=>{
   // Always reopen exact project scope: a polling read can otherwise have
   // replaced the held view just before the user's real task selection.
   const scoped=await this.backend.selectProject(project,signal);
   if(!this.current(c))return;
   const selected=await this.backend.selectTask(project,scoped,taskId,signal);if(!this.current(c))return;
   this.projectSnapshot=scoped;this.publishResearch(selected);
  });
 }
 private onResearchIntent(intent:CommandEnvelope){
  if(this.mode!=='research'||!this.project||!this.projectSnapshot||this.researchSnapshot!==this.projectSnapshot||intent.type!=='research.intent'||intent.version!==1||intent.projectId!==this.project.id||intent.taskId!==this.project.id||intent.expectedRevision!==this.projectSnapshot.revision||intent.command.kind!=='select_task')return;
  void this.selectTask(this.project,intent.command.taskId);
 }
}
const root=document.getElementById('browser-root');
if(root){const workbench=new BrowserWorkbench(root,new BrowserReadHost());void workbench.start()}
