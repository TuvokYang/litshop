// Actual development browser frontend. No fixtures, no VS Code APIs; native
// server translates fixed read-only same-origin HTTP into the real litshopd RPC.
import {LibraryView} from './library-view.js';
import {matchLibraryIntent,type LibrarySnapshot,type LibraryIntent,type LibraryItemSummary} from './library-contracts.js';
import {ResearchView} from './research-view.js';
import type {CommandEnvelope,ResearchSnapshot} from './contracts.js';
import {BrowserReadHost,previewErrorCategory,type BrowserCapabilities,type LibraryPage,type ProjectPage,type ResearchProject} from './browser-host.js';
type Mode='library'|'research';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const button=(text:string,action:()=>void,cls='')=>{const b=el('button',cls,text);b.type='button';b.onclick=action;return b};
class BrowserWorkbench{
 private caps?:BrowserCapabilities;
 private mode?:Mode;
 private active?:AbortController;
 private shell=el('div','browser-shell');
 private nav=el('nav','browser-nav');
 private sidebar=el('aside','browser-sidebar');
 private tree=el('div','browser-tree');
 private expanded=true;
 private content=el('main','browser-content');
 private status=el('div','browser-status');
 private libraryView?:LibraryView;
 private researchView?:ResearchView;
 private libraryPage?:LibraryPage;
 private librarySnapshot?:LibrarySnapshot;
 private projectPage?:ProjectPage;
 private project?:ResearchProject;
 private projectSnapshot?:ResearchSnapshot;
 private researchSnapshot?:ResearchSnapshot;
 private revision=0;
 constructor(root:HTMLElement,private readonly backend:BrowserReadHost){
  const header=el('header','browser-header');const mark=el('div','browser-mark');mark.append(this.glyph('app-mark'));header.append(mark);
  this.status.setAttribute('role','status');this.status.hidden=true;
  const surface=el('div','browser-surface');surface.append(this.status,this.content);this.sidebar.append(this.tree);const body=el('div','browser-workbench-body');body.append(this.nav,this.sidebar,surface);
  this.shell.append(header,body);root.replaceChildren(this.shell);this.renderNav();
 }
 private glyph(name:string){const image=el('img','browser-glyph');image.src=new URL('icons/'+name+'.svg',import.meta.url).href;image.alt='';image.setAttribute('aria-hidden','true');return image}
 private renderNav(){
  this.shell.dataset.mode=this.mode??'library';this.nav.replaceChildren();this.nav.setAttribute('aria-label','工作台');
  for(const [mode,label] of [['library','文献'],['research','研究']] as const){
   const b=button('',()=>void this.switchMode(mode),'browser-nav-item');b.append(this.glyph(mode));b.title=label;b.setAttribute('aria-label',label);b.classList.toggle('active',mode===this.mode);b.setAttribute('aria-current',mode===this.mode?'page':'false');this.nav.append(b);
  }
 }
 private current(controller:AbortController){return this.active===controller&&!controller.signal.aborted}
 private showError(){this.status.textContent='连接失败';this.status.hidden=false}
 private resetError(){this.status.hidden=true;this.status.textContent=''}
 private async work(operation:(signal:AbortSignal,controller:AbortController)=>Promise<void>){
  this.active?.abort();const c=new AbortController();this.active=c;this.resetError();
  try{await operation(c.signal,c)}catch(error){if(this.current(c)){console.warn('[litshop-preview]',previewErrorCategory(error));this.showError()}}
 }
 async switchMode(mode:Mode){
  const previous=this.mode;
  this.mode=mode;this.expanded=true;this.renderNav();this.tree.replaceChildren();this.content.replaceChildren();
  this.librarySnapshot=undefined;this.project=undefined;this.projectSnapshot=undefined;this.researchSnapshot=undefined;this.libraryPage=undefined;this.projectPage=undefined;
  this.libraryView=mode==='library'?new LibraryView(this.content,{send:intent=>this.onLibraryIntent(intent)}):undefined;
  this.researchView=mode==='research'?new ResearchView(this.content,{send:intent=>this.onResearchIntent(intent)}):undefined;
  await this.work(async(signal,c)=>{
   if(previous&&previous!==mode)await this.backend.clear(previous,signal);
   const caps=await this.backend.capabilities(signal);if(!this.current(c))return;this.caps=caps;
   if(mode==='library'){
    const page=await this.backend.library(signal);if(!this.current(c))return;this.libraryPage=page;this.publishLibrary();
    if(page.items[0])await this.fetchLibraryItem(page.items[0],signal,c);
   }else{
    const page=await this.backend.projects(signal);if(!this.current(c))return;this.projectPage=page;this.renderResearchTree();
   }
  });
 }
 private publishLibrary(detail?:LibrarySnapshot['detail'],locale:LibrarySnapshot['locale']='zh-CN'){
  if(!this.libraryPage||!this.libraryView)return;
  const snapshot:LibrarySnapshot={viewRevision:++this.revision,locale,mode:'list_detail',items:this.libraryPage.items,selectedItemId:detail?.summary.id,detail,canSelect:true,canSearch:false,hasMore:false,canReviewMetadata:false};
  if(!this.libraryView.applyHostMessage({version:1,type:'library.snapshot',snapshot}))throw new Error('Invalid library projection');this.librarySnapshot=snapshot;
  // The bridge exposes the first bounded page only; don't pretend there is a
  // working next-page operation. Indicate additional records without a button.
  this.tree.replaceChildren();const all=button('我的文献',()=>void this.switchMode('library'),'browser-all-library');all.classList.add('selected');this.tree.append(all);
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
  this.tree.append(el('div','browser-research-heading','研究'));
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
 private publishResearch(snapshot:ResearchSnapshot){
  if(!this.researchView)return;
  // New explicit host fetch may use same journal revision for another view.
  // Clear presentation only on explicit navigation; no old data is rebound.
  if(this.researchSnapshot?.projectId!==snapshot.projectId||this.researchSnapshot.taskId!==snapshot.taskId||this.researchSnapshot.revision>=snapshot.revision)this.researchView.applyHostMessage({version:1,type:'research.clear'});
  if(!this.researchView.applyHostMessage({version:1,type:'research.snapshot',snapshot}))throw new Error('Invalid research projection');
  this.researchSnapshot=snapshot;this.renderResearchTree();
 }
 private async selectProject(project:ResearchProject){
  if(this.mode!=='research'||!this.caps?.researchProgress||!this.projectPage?.projects.some(p=>p.id===project.id&&p.generation===project.generation))return;
  await this.work(async(signal,c)=>{
   const snapshot=await this.backend.selectProject(project,signal);if(!this.current(c))return;
   this.project=project;this.expanded=true;this.projectSnapshot=snapshot;this.publishResearch(snapshot);
  });
 }
 private async selectTask(project:ResearchProject,taskId:string){
  if(this.mode!=='research'||!this.caps?.researchProgress||project.id!==this.project?.id||!this.projectSnapshot?.progress?.canSelectTask||!this.projectSnapshot.progress.tasks?.some(task=>task.id===taskId))return;
  await this.work(async(signal,c)=>{
   // Switch from an individual task via a fresh exact project selection;
   // never reuse an expired view/cursor merely because the task name matches.
   let scoped=this.projectSnapshot!;
   if(this.researchSnapshot!==scoped)scoped=await this.backend.selectProject(project,signal);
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
if(root){const workbench=new BrowserWorkbench(root,new BrowserReadHost());void workbench.switchMode('library')}
