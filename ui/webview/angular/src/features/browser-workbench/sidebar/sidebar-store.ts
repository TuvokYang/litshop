import { DestroyRef, Injectable, InjectionToken, computed, inject, signal } from '@angular/core';
import type {
  BrowserCapabilities, IndependentChatPage, IndependentChatSummary, ProjectPage, ResearchProject,
} from '../../../../../src/browser-host.js';
import { taskDisplayTitle, type ResearchSnapshot } from '../../../../../src/contracts.js';
import type { CoordinatorSnapshot } from '../../../../../src/coordinator-presentation.js';
import { projectSidebarTaskRows, sidebarSectionSplit, sidebarVisualDepth } from '../../../../../src/sidebar-tree.js';

import type {NativeCollectionTree,NativeCollectionSelection} from '../../native-reader-owner/native-collection-tree';
import {projectCollectionTree} from './collection-tree-presenter';
import type {LibrarySnapshot} from '../../../../../src/library-contracts.js';
import type {NativeReaderChoice} from '../../native-reader';

export interface SidebarProjection {
  readonly epoch: number | string;
  readonly mode: 'library' | 'research';
  readonly locale: 'zh-CN' | 'en-US';
  readonly capabilities?: BrowserCapabilities;
  readonly projectPage?: ProjectPage;
  readonly projectPaging?: { readonly depth:number; readonly nextToken?:string };
  readonly project?: ResearchProject;
  readonly projectSnapshot?: ResearchSnapshot;
  readonly coordinator?: CoordinatorSnapshot;
  readonly selectedTask?: string;
  readonly coordinatorSelected?: boolean;
  readonly chatPage?: IndependentChatPage;
  readonly selectedChat?: IndependentChatSummary;
  readonly resultRoot?: boolean;
  readonly collectionTree?:NativeCollectionTree;
  readonly selectedCollection?:NativeCollectionSelection;
  readonly resultUnverified?: number;
  readonly libraryPage?: {readonly scopeKey:string;readonly snapshot:LibrarySnapshot;readonly previousRevision?:number};
  readonly readerChildren?: {readonly serial:number;readonly itemId:string;readonly itemRevision:string;readonly choices:readonly NativeReaderChoice[];readonly truncated:boolean};
  readonly nativeReferenceAvailable?:boolean;
  readonly busy?: boolean;
}
type Base = { readonly epoch: SidebarProjection['epoch'] };
type ReferenceCoordinates = Base & {readonly scopeKey:string;readonly viewRevision:number;readonly itemId:string;readonly itemRevision:string};
type ReferenceOpenIntent = ReferenceCoordinates & {kind:'open-reference'};
type ReferenceChildIntent = ReferenceCoordinates & {kind:'open-reference-child';readonly readerSerial:number;readonly handle:string};
export interface SidebarReferenceActivation {readonly intent:ReferenceOpenIntent|ReferenceChildIntent;readonly event:Event}
export type SidebarIntent = Base & (
  | { kind: 'library-all' }
  | (ReferenceCoordinates & {kind:'inspect-reference'})
  | ReferenceOpenIntent
  | ReferenceChildIntent
  | {kind:'more-references'|'previous-references';scopeKey:string;viewRevision:number}
  | { kind: 'library-results' }
  | { kind:'select-collection';selection:NativeCollectionSelection }
  | { kind:'more-collections';treeOwner:string;organizationRevision:string;token:string }
  | { kind:'refresh-collections' }
  | { kind: 'select-project'; project: ResearchProject }
  | { kind: 'more-projects'; cursor:string; depth:number }
  | { kind: 'previous-projects'; depth:number }
  | { kind: 'select-coordinator'; project: ResearchProject; conversationId: string; coordinatorRevision: string; viewRevision: number }
  | { kind: 'select-task'; project: ResearchProject; taskId: string; viewRevision: number; taskRevision?: string }
  | { kind: 'select-chat'; chat: IndependentChatSummary }
  | { kind: 'create-chat' }
  | { kind: 'more-chats'; cursor: string }
);
export type SidebarSection = 'library' | 'research' | 'chats';
export interface SidebarRow {
  readonly key: string;
  readonly epoch: SidebarProjection['epoch'];
  readonly branchTaskId?: string;
  readonly collectionId?:string;
  readonly kind: 'project' | 'coordinator' | 'task' | 'chat' | 'library' | 'collection' | 'reference' | 'reference-child';
  readonly title: string;
  readonly tooltip?: string;
  readonly description?: string;
  readonly iconSrc: string;
  readonly depth: number;
  readonly visualDepth: number;
  readonly tree: boolean;
  readonly hasChildren: boolean;
  readonly expanded: boolean;
  readonly selected: boolean;
  readonly disabled: boolean;
  readonly count?: string;
  readonly status?: string;
  readonly intent?: SidebarIntent;
  readonly outerClass: string;
  readonly innerClass: string;
}
interface SplitDrag {
  readonly pointer: number;
  readonly target: HTMLElement;
  readonly startY: number;
  readonly startFraction: number;
}
export const SIDEBAR_GLYPH = new InjectionToken<(name: string) => string>('Sidebar shipped icon resolver');

const labels = (en: boolean) => en ? {
  library: 'Library', all: 'My Library', results: 'Research results', unclassified:'Unclassified', moreCollections:'More classifications', refreshCollections:'Reload classifications', moreReferences:'Next page',previousReferences:'Previous page',partialChildren:'More attachments or notes exist', research: 'Research', chats: 'Chats',
  newChat: 'New conversation', moreChats: 'More conversations', moreRecords: 'More conversations exist', nextProjects:'Next page', previousProjects:'Previous page',
  moreTasks: 'Only loaded tasks are shown', moreProjects: 'Only loaded research is shown',
  unverified: 'Unverified candidates: ', assigned: 'Assigned ', original: 'Original task: ',
  expand: 'Expand', collapse: 'Collapse', split: 'Research and conversations height',
} : {
  library: '文献', all: '我的文献', results: '研究成果', unclassified:'未分类', moreCollections:'更多分类', refreshCollections:'重新加载分类', moreReferences:'下一页',previousReferences:'上一页',partialChildren:'还有附件或笔记', research: '研究', chats: '对话',
  newChat: '新建对话', moreChats: '更多对话', moreRecords: '还有更多记录', nextProjects:'下一页', previousProjects:'上一页',
  moreTasks: '仅显示已加载任务', moreProjects: '仅显示已加载研究',
  unverified: '本页未核验成果：', assigned: '已分派 ', original: '原始任务：',
  expand: '展开', collapse: '折叠', split: '研究与对话分区高度',
};
const projectKey = (p: ResearchProject) => JSON.stringify([p.id, p.generation]);
const counts = (value: { done: number; total: number }): string => value.done + '/' + value.total;
const sameIntent = (a?: SidebarIntent, b?: SidebarIntent): boolean =>
  a !== undefined && b !== undefined && JSON.stringify(a) === JSON.stringify(b);

@Injectable()
export class BrowserSidebarStore {
  private readonly destroy = inject(DestroyRef);
  private readonly glyph = inject(SIDEBAR_GLYPH, { optional: true }) ?? ((name: string) => './icons/' + name + '.svg');
  private readonly projection = signal<SidebarProjection | null>(null);
  private readonly collapsedSections = signal<ReadonlySet<SidebarSection>>(new Set());
  private readonly collapsedTasks = signal<ReadonlySet<string>>(new Set());
  private readonly openCollections=signal<ReadonlySet<string>>(new Set());
  private readonly libraryExpanded=signal(true);
  private readonly resultsExpanded=signal(true);
  /** One current issued reference may display its actual selected children. */
  private readonly expandedReference=signal<string|null>(null);
  private readonly expanded = signal(true);
  private readonly height = signal(0);
  private readonly requestedShare = signal(.5);
  private drag: SplitDrag | null = null;
  private stopObserver: (() => void) | null = null;

  readonly view = computed(() => {
    const p = this.projection();
    const t = labels(p?.locale === 'en-US');
    if (!p) return null;
    const caps = p.capabilities, base = { epoch: p.epoch };
    const collapsed = this.collapsedSections();
    const libraryOpen = !collapsed.has('library');
    const researchOpen = !collapsed.has('research');
    const chatsOpen = !collapsed.has('chats');
    const hasChats = p.mode === 'research' && caps?.independentChatRead === true && p.chatPage !== undefined;
    const splitVisible = hasChats && researchOpen && chatsOpen;
    const split = sidebarSectionSplit(Math.max(0, this.height() - 8), this.requestedShare());
    const make = (value: Omit<SidebarRow, 'visualDepth' | 'disabled' | 'epoch'>): SidebarRow => ({
      ...value, epoch: p.epoch, visualDepth: sidebarVisualDepth(value.depth), disabled: !!p.busy,
    });
    const library: SidebarRow[] = [];
    const research: SidebarRow[] = [];
    const chats: SidebarRow[] = [];
    const plain = { depth: 0, tree: false, hasChildren: false, expanded: false };

    if (p.mode === 'library') {
      const tree=caps?.libraryTree===true?p.collectionTree:undefined;
      const current=caps?.libraryTree===true?p.libraryPage:undefined;
      const referenceRows=(depth:number):SidebarRow[]=>{
        if(!current||current.snapshot.mode!=='list_detail'||!current.snapshot.canSelect)return [];
        const page=current.snapshot,rows:SidebarRow[]=[];
        for(const item of page.items){
          const key='reference:'+current.scopeKey+':'+item.id+':'+item.revision;
          const exactChildren=page.selectedItemId===item.id&&page.detail?.summary.revision===item.revision&&p.readerChildren?.itemId===item.id&&p.readerChildren.itemRevision===item.revision?p.readerChildren:undefined;
          const expanded=this.expandedReference()===key;
          const coordinates={...base,scopeKey:current.scopeKey,viewRevision:page.viewRevision,itemId:item.id,itemRevision:item.revision};
          rows.push(make({key,kind:'reference',title:item.title,iconSrc:this.glyph('lit-unit'),depth,tree:true,
            hasChildren:!exactChildren||exactChildren.choices.length>0,expanded:expanded&&(!exactChildren||exactChildren.choices.length>0),
            selected:page.selectedItemId===item.id,intent:{...coordinates,kind:'open-reference'},
            outerClass:'browser-tree-node browser-reference-row',innerClass:'browser-tree-row'}));
          if(expanded&&exactChildren){
            for(const child of exactChildren.choices){
              const suffix=child.kind==='publication'?/\.(html?|md|markdown)$/i.exec(child.title)?.[1]?.toLowerCase():undefined;
              const label=child.kind==='pdf'?'PDF':child.kind==='epub'?'EPUB':child.kind==='rich_note'?(p.locale==='en-US'?'Note':'笔记'):suffix?.startsWith('htm')?'HTML':suffix?'MD':p.locale==='en-US'?'Document':'文档';
              const icon=child.kind==='pdf'?'pdf':child.kind==='rich_note'?'note':child.kind==='epub'?'lit-unit':'document';
              rows.push(make({key:key+':child:'+child.handle,kind:'reference-child',title:child.title,count:label,iconSrc:this.glyph(icon),depth:depth+1,tree:true,
                hasChildren:false,expanded:false,selected:false,intent:{...coordinates,kind:'open-reference-child',readerSerial:exactChildren.serial,handle:child.handle},
                outerClass:'browser-tree-node browser-reference-child',innerClass:'browser-tree-row'}));
            }
            if(exactChildren.truncated)rows.push(make({key:key+':truncated',kind:'reference-child',title:t.partialChildren,iconSrc:this.glyph('list'),depth:depth+1,tree:true,
              hasChildren:false,expanded:false,selected:false,outerClass:'browser-tree-node browser-reference-child',innerClass:'browser-tree-row'}));
          }
        }
        const paging=(kind:'more-references'|'previous-references',title:string)=>make({key:current.scopeKey+':'+kind,kind:'library',title,iconSrc:this.glyph('chevron-right'),depth,tree:true,hasChildren:false,expanded:false,selected:false,
         intent:{...base,kind,scopeKey:current.scopeKey,viewRevision:page.viewRevision},outerClass:'browser-tree-node browser-reference-page'+(kind==='previous-references'?' previous-page':''),innerClass:'browser-tree-row'});
        if(current.previousRevision===page.viewRevision)rows.splice(0,0,paging('previous-references',t.previousReferences));
        if(page.hasMore)rows.push(paging('more-references',t.moreReferences));
        return rows;
      };
      const allOpen=this.libraryExpanded();
      const allActive=!p.resultRoot&&!p.selectedCollection;
      library.push(make({ ...plain, key: 'all-library', kind: 'library', title: t.all, iconSrc: this.glyph('library'),
        ...(tree||allActive&&current?{tree:true,hasChildren:true,expanded:allOpen,...(tree?{count:String(tree.total)}:{})}:{}),
        selected: allActive,intent: caps?.library === true ? { ...base, kind: 'library-all' } : undefined,
        outerClass: tree||allActive&&current?'browser-tree-node browser-library-root':'', innerClass: tree||allActive&&current?'browser-tree-row':'browser-all-library' }));
      if(tree&&allOpen){
        const projected=projectCollectionTree(tree,this.openCollections(),t.unclassified);
        let referenceInsertion:number|undefined,referenceDepth=1;
        for(let i=0;i<projected.length;i++){
          const row=projected[i]!;
          const active=!p.resultRoot&&p.selectedCollection?.treeOwner===tree.treeOwner&&p.selectedCollection.organizationRevision===tree.organizationRevision&&p.selectedCollection.collection===row.collection;
          const hasPage=active&&!!current&&(current.snapshot.items.length>0||current.snapshot.hasMore||current.previousRevision!==undefined);
          const open=this.openCollections().has(row.collection);
          library.push(make({key:row.key,kind:'collection',collectionId:row.collection,title:row.title,iconSrc:this.glyph(row.collection==='unclassified'?'lit-unit':'list'),
            depth:row.depth,tree:true,hasChildren:row.hasChildren||hasPage,expanded:row.expanded||hasPage&&open,count:row.count,
            selected:active,intent:{...base,kind:'select-collection',selection:row.selection},outerClass:'browser-tree-node browser-collection-row',innerClass:'browser-tree-row'}));
          if(hasPage&&open){
            let end=i+1;while(end<projected.length&&projected[end]!.depth>row.depth)end++;
            referenceInsertion=1+end;referenceDepth=row.depth+1;
          }
        }
        if(referenceInsertion!==undefined)library.splice(referenceInsertion,0,...referenceRows(referenceDepth));
        else if(allActive)library.push(...referenceRows(1));
      }
      else if(allOpen&&allActive&&current)library.push(...referenceRows(1));
      if (caps?.sealedResearchResultList){
        const hasPage=!!(p.resultRoot&&current&&(current.snapshot.items.length||current.snapshot.hasMore||current.previousRevision!==undefined));
        library.push(make({...plain,key:'sealed-results',kind:'library',title:t.results,iconSrc:this.glyph('research'),
          ...(hasPage?{tree:true,hasChildren:true,expanded:this.resultsExpanded()}:{}),
          selected:!!p.resultRoot,intent:{...base,kind:'library-results'},
          outerClass:hasPage?'browser-tree-node browser-library-root':'',innerClass:hasPage?'browser-tree-row':'browser-all-library browser-results-root'}));
        if(hasPage&&this.resultsExpanded())library.push(...referenceRows(1));
      }
    }
    if (p.mode === 'research' && p.projectPage) {
      for (const project of p.projectPage.projects) {
        const key = projectKey(project);
        const active = p.project !== undefined && projectKey(p.project) === key;
        const expanded = active && this.expanded();
        const snapshot = active && p.projectSnapshot?.projectId === project.id
          && p.projectSnapshot.taskId === project.id && p.projectSnapshot.progress?.selection === 'project'
          && (p.projectSnapshot.progress.projectGeneration === undefined || p.projectSnapshot.progress.projectGeneration === project.generation)
          ? p.projectSnapshot : undefined;
        const progress = snapshot?.progress;
        research.push(make({
          key: 'project:' + key, kind: 'project', title: project.name, iconSrc: this.glyph('research'), depth: 0,
          tree: true, hasChildren: caps?.researchProgress === true, expanded, selected: active,
          count: progress ? counts(progress.taskCounts) : undefined,
          intent: caps?.researchProgress ? { ...base, kind: 'select-project', project } : undefined,
          outerClass: 'browser-tree-node browser-project-row', innerClass: 'browser-tree-row',
        }));
        if (!expanded || !snapshot || !progress || !caps?.researchProgress) continue;
        const coordinator = p.coordinator?.projectId === project.id && p.coordinator.generation === project.generation
          && p.coordinator.viewRevision === snapshot.revision ? p.coordinator : undefined;
        const main = coordinator?.main;
        if (main) research.push(make({
          key: 'coordinator:' + key + ':' + main.conversationId, kind: 'coordinator', title: main.title ?? main.name,
          iconSrc: this.glyph('agent-coordinator'), depth: 1, tree: true, hasChildren: false, expanded: false,
          selected: !!p.coordinatorSelected, count: counts(main.todoCounts),
          intent: { ...base, kind: 'select-coordinator', project, conversationId: main.conversationId,
            coordinatorRevision: main.revision, viewRevision: snapshot.revision },
          outerClass: 'browser-tree-node browser-task-tree-node', innerClass: 'browser-tree-row task coordinator',
        }));
        if (progress.tasks) {
          for (const entry of projectSidebarTaskRows(progress.tasks, this.collapsedTasks())) {
            const task = entry.task;
            const title = taskDisplayTitle(task.title, task.permanentTitle);
            const role = task.actualAgent?.role ?? task.assignedRole?.role;
            research.push(make({
              key: 'task:' + key + ':' + task.id, branchTaskId: task.id, kind: 'task', title, depth: entry.depth + 1, tree: true,
              tooltip: title !== task.title ? t.original + task.title : undefined,
              description: !task.actualAgent?.role && task.assignedRole ? t.assigned + task.assignedRole.name : undefined,
              iconSrc: this.glyph(role ? 'agent-' + role : 'list'), hasChildren: entry.hasChildren, expanded: entry.expanded,
              selected: !p.coordinatorSelected && p.selectedTask === task.id,
              status: task.status, count: counts(task.todoCounts),
              intent: progress.canSelectTask === true ? { ...base, kind: 'select-task', project, taskId: task.id,
                viewRevision: snapshot.revision, ...(task.taskRevision ? { taskRevision: task.taskRevision } : {}) } : undefined,
              outerClass: 'browser-tree-node browser-task-tree-node', innerClass: 'browser-tree-row task',
            }));
          }
        }
      }
    }
    if (hasChats) {
      for (const chat of p.chatPage!.chats) chats.push(make({
        ...plain, key: 'chat:' + chat.id, kind: 'chat', title: chat.title || t.newChat, iconSrc: this.glyph('chat'),
        selected: p.selectedChat?.id === chat.id && p.selectedChat.revision === chat.revision,
        intent: { ...base, kind: 'select-chat', chat }, outerClass: '', innerClass: 'browser-tree-row task browser-chat-row',
      }));
    }

    const activeProject = p.mode === 'research' && p.projectPage?.projects.some(row => p.project && projectKey(row) === projectKey(p.project)) ? p.project : undefined;
    const activeSnapshot = activeProject && p.projectSnapshot?.projectId === activeProject.id
      && p.projectSnapshot.taskId === activeProject.id && p.projectSnapshot.progress?.selection === 'project'
      && (p.projectSnapshot.progress.projectGeneration === undefined || p.projectSnapshot.progress.projectGeneration === activeProject.generation)
      ? p.projectSnapshot : undefined;
    const paging=p.mode==='research'&&(caps as (BrowserCapabilities&{researchPagination?:true})|undefined)?.researchPagination===true?p.projectPaging:undefined;
    const moreProjects=paging&&paging.depth<128&&p.projectPage?.hasMore&&paging.nextToken?{...base,kind:'more-projects' as const,cursor:paging.nextToken,depth:paging.depth}:undefined;
    const previousProjects=paging&&paging.depth>0?{...base,kind:'previous-projects' as const,depth:paging.depth}:undefined;
    const moreTasks = !!(this.expanded() && activeSnapshot?.progress?.hasMoreTasks && caps?.researchProgress);
    const createChat = hasChats && caps?.independentChatCreate ? { ...base, kind: 'create-chat' as const } : undefined;
    const moreChats = hasChats && p.chatPage?.hasMore && p.chatPage.nextBefore
      ? { ...base, kind: 'more-chats' as const, cursor: p.chatPage.nextBefore } : undefined;
    const tree=p.mode==='library'&&caps?.libraryTree===true?p.collectionTree:undefined;
    const moreCollections=tree?.nextToken&&this.libraryExpanded()?{...base,kind:'more-collections' as const,treeOwner:tree.treeOwner,organizationRevision:tree.organizationRevision,token:tree.nextToken}:undefined;
    const refreshCollections=p.mode==='library'&&caps?.libraryTree===true&&!tree?{...base,kind:'refresh-collections' as const}:undefined;
    return {
      t, mode: p.mode, busy: !!p.busy, libraryOpen, researchOpen, chatsOpen,
      library, research, chats, hasChats, createChat, moreChats,moreProjects,previousProjects,moreCollections,refreshCollections,
      moreTaskRecords: moreTasks, moreProjectRecords: !!p.projectPage?.hasMore&&!moreProjects,
      moreChatRecords: hasChats && !!p.chatPage?.hasMore && !moreChats,
      unverified: caps?.sealedResearchResultList && p.resultRoot && p.resultUnverified
        ? t.unverified + p.resultUnverified : '',
      splitVisible, researchShare: split.fraction, chatsShare: 1 - split.fraction,
      splitMin: Math.round(split.min * 100), splitMax: Math.round(split.max * 100), splitNow: Math.round(split.fraction * 100),
      downIcon: this.glyph('chevron-down'), rightIcon: this.glyph('chevron-right'), addIcon: this.glyph('add'),
    };
  });

  constructor() {
    this.destroy.onDestroy(() => {
      this.retireDrag();
      this.stopObserver?.();
    });
  }

  receive(next: SidebarProjection): void {
    const previous = this.projection();
    const changedScope = previous?.epoch !== next.epoch
      || (previous?.project ? projectKey(previous.project) : null) !== (next.project ? projectKey(next.project) : null);
    if (changedScope) {
      this.collapsedTasks.set(new Set());
      this.expanded.set(true);
      this.expandedReference.set(null);
    }
    if(previous?.collectionTree?.treeOwner!==next.collectionTree?.treeOwner||previous?.collectionTree?.organizationRevision!==next.collectionTree?.organizationRevision){
      this.openCollections.set(new Set());this.libraryExpanded.set(true);this.resultsExpanded.set(true);this.expandedReference.set(null);
    }
    if(next.selectedCollection&&(previous?.selectedCollection?.collection!==next.selectedCollection.collection||
      previous?.selectedCollection?.treeOwner!==next.selectedCollection.treeOwner)){
      this.openCollections.update(old=>{
        const open=new Set(old);let id:string|undefined=next.selectedCollection!.collection;
        for(let depth=0;id&&depth<128;depth++){
          open.add(id);id=next.collectionTree?.collections.find(node=>node.id===id)?.parentId;
        }
        return open;
      });
    }
    if(previous?.libraryPage?.scopeKey!==next.libraryPage?.scopeKey)this.expandedReference.set(null);
    this.projection.set(next);
    if (!this.view()?.splitVisible || changedScope) this.retireDrag();
  }

  toggleSection(section: SidebarSection): void {
    const view = this.view();
    if (!view || (section === 'library' ? view.mode !== 'library' : view.mode !== 'research')
      || (section === 'chats' && !view.hasChats)) return;
    this.collapsedSections.update(previous => {
      const next = new Set(previous);
      if (next.has(section)) next.delete(section);
      else next.add(section);
      return next;
    });
    if (!this.view()?.splitVisible) this.retireDrag();
  }

  activate(row: SidebarRow): SidebarIntent | undefined {
    const current = this.currentRow(row.key);
    if (!current || current.epoch !== row.epoch || current.disabled || !sameIntent(row.intent, current.intent)) return undefined;
    return current.intent;
  }

  referenceActivation(row:SidebarRow,event:Event):SidebarReferenceActivation|undefined{
    const intent=this.activate(row);
    if(!event.isTrusted||!intent||!['open-reference','open-reference-child'].includes(intent.kind))return;
    return {intent:intent as ReferenceOpenIntent|ReferenceChildIntent,event};
  }

  toggleRow(row: SidebarRow, expand?: boolean): SidebarIntent | undefined {
    const current = this.currentRow(row.key);
    if (!current?.hasChildren || current.epoch !== row.epoch || (expand !== undefined && current.expanded === expand)) return;
    if(current.kind==='reference'){
      if(current.disabled||current.intent?.kind!=='open-reference'||!sameIntent(row.intent,current.intent))return;
      const open=expand??!current.expanded;
      this.expandedReference.set(open?current.key:null);
      if(!open)return;
      const p=this.projection(),children=p?.readerChildren,i=current.intent;
      if(children&&children.itemId===i.itemId&&children.itemRevision===i.itemRevision&&p?.libraryPage?.snapshot.selectedItemId===i.itemId)return;
      return {...i,kind:'inspect-reference'};
    }
    if(current.kind==='library'&&current.key==='sealed-results'){this.resultsExpanded.set(expand??!current.expanded);}
    else if(current.kind==='library'&&current.key==='all-library'){this.libraryExpanded.set(expand??!current.expanded);}
    else if(current.kind==='collection'){
      if(!sameIntent(row.intent,current.intent)||!current.collectionId)return;
      const id=current.collectionId;
      this.openCollections.update(previous=>{const next=new Set(previous);if(expand??!current.expanded)next.add(id);else next.delete(id);return next;});
    }else if (row.kind === 'project') {
      if (current.selected) this.expanded.set(expand ?? !current.expanded);
      else if (expand !== false) return this.activate(row);
    } else if (row.kind === 'task') {
      // A hidden/unmounted row key or different exact owner action must
      // never carry over branch state to a replacement project.
      if (row.intent && !sameIntent(row.intent, current.intent)) return;
      const taskId = current.branchTaskId;
      if (!taskId) return;
      this.collapsedTasks.update(previous => {
        const next = new Set(previous);
        if (expand ?? !current.expanded) next.delete(taskId);
        else next.add(taskId);
        return next;
      });
    }
    return;
  }

  rowKey(row: SidebarRow, event: KeyboardEvent): SidebarIntent | undefined {
    if (!row.hasChildren || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return;
    event.preventDefault();
    return this.toggleRow(row, event.key === 'ArrowRight');
  }

  invoke(intent: SidebarIntent | undefined): SidebarIntent | undefined {
    const view = this.view();
    if (!view || view.busy || !intent) return;
    const current = intent.kind === 'create-chat' ? view.createChat : intent.kind === 'more-chats' ? view.moreChats : intent.kind==='more-projects'?view.moreProjects:intent.kind==='previous-projects'?view.previousProjects:intent.kind==='more-collections'?view.moreCollections:intent.kind==='refresh-collections'?view.refreshCollections:undefined;
    return sameIntent(intent, current) ? current : undefined;
  }

  private currentRow(key: string): SidebarRow | undefined {
    const view = this.view();
    if (!view) return;
    return [
      ...(view.libraryOpen ? view.library : []), ...(view.researchOpen ? view.research : []),
      ...(view.chatsOpen ? view.chats : []),
    ].find(row => row.key === key);
  }

  measure(height: number): void { this.height.set(height); }

  observe(tree: HTMLElement): void {
    this.stopObserver?.();
    const measure = () => this.measure(tree.getBoundingClientRect().height);
    measure();
    if (typeof ResizeObserver === 'function') {
      const observer = new ResizeObserver(measure);
      observer.observe(tree);
      this.stopObserver = () => observer.disconnect();
    } else if (tree.ownerDocument.defaultView) {
      const window = tree.ownerDocument.defaultView;
      window.addEventListener('resize', measure, { passive: true });
      this.stopObserver = () => window.removeEventListener('resize', measure);
    }
  }

  splitterKey(event: KeyboardEvent): void {
    if (!this.view()?.splitVisible) return;
    const height = this.height() - 8;
    if (height <= 0) return;
    const split = sidebarSectionSplit(height, this.requestedShare());
    let next: number;
    if (event.key === 'Home') next = split.min;
    else if (event.key === 'End') next = split.max;
    else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      next = split.fraction + (event.key === 'ArrowUp' ? -16 : 16) / height;
    } else return;
    event.preventDefault();
    this.retireDrag();
    this.setShare(next);
  }

  splitterDown(event: PointerEvent): void {
    if (!this.view()?.splitVisible || event.button !== 0 || event.isPrimary === false || this.drag
      || !Number.isFinite(event.clientY)) return;
    const target = event.currentTarget as HTMLElement | null;
    if (!target || typeof target.setPointerCapture !== 'function') return;
    try { target.setPointerCapture(event.pointerId); } catch { return; }
    this.drag = { pointer: event.pointerId, target, startY: event.clientY, startFraction: this.view()!.researchShare };
    target.focus({ preventScroll: true });
    event.preventDefault();
  }

  splitterMove(event: PointerEvent): void {
    const drag = this.drag;
    if (!drag || drag.pointer !== event.pointerId || event.currentTarget !== drag.target
      || !Number.isFinite(event.clientY)) return;
    const height = this.height() - 8;
    if (height > 0) this.setShare(drag.startFraction + (event.clientY - drag.startY) / height);
  }

  splitterEnd(event: PointerEvent): void {
    if (this.drag?.pointer === event.pointerId) this.retireDrag();
  }

  private setShare(fraction: number): void {
    if (this.view()?.splitVisible) this.requestedShare.set(sidebarSectionSplit(this.height() - 8, fraction).fraction);
  }

  private retireDrag(): void {
    const drag = this.drag;
    this.drag = null;
    if (drag?.target.hasPointerCapture?.(drag.pointer)) {
      try { drag.target.releasePointerCapture(drag.pointer); } catch { /* already released */ }
    }
  }
}
