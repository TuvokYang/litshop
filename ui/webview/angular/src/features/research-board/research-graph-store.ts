import {computed, Injectable, signal} from '@angular/core';
import {boardCardPresentation, boardCoordinatorPresentation, type BoardCardPresentation} from '../../../../src/research-board-graph.js';
import type {BoardGraphProjection} from '../../../../src/research-board-shell.js';
import {layoutTopologyForViewport, topologyFitScale, type PositionedTopologyNode, type TopologyLayout} from '../../../../src/topology-layout.js';

export type BoardLocale = 'zh-CN' | 'en-US';
export type BoardSelection = {id: string; kind: 'task' | 'coordinator'};
export interface BoardCardView {
  id: string; target: BoardSelection; title: string; className: string; disabled: boolean;
  at: PositionedTopologyNode; presentation: BoardCardPresentation; ariaLabel: string;
  complete: boolean; tooltip: string; ring: string; ringValue: string; latest: string | null; summaryTooltip: string;
  metrics: readonly {label: string; value: string; tooltip: string}[];
  blockers: string; todos: readonly {title: string; status: string}[];
}
type Size = {width: number; height: number};
type Transform = {x: number; y: number; scale: number};
let markerSequence = 0;
const clamp = (n: number, min: number, max: number) => Math.min(max, Math.max(min, n));

/** One graph instance, no RPC discovery, synthetic records, or permission decisions.
 * Coordinates are re-computed only for structural changes, using the same checked
 * graph algorithm; pane resizing and zooming affect only the viewport transform. */
@Injectable()
export class ResearchGraphStore {
  private view = signal<BoardGraphProjection | undefined>(undefined);
  private language = signal<BoardLocale>('zh-CN');
  private viewport = signal<Size>({width: 0, height: 0});
  private geometry = signal<TopologyLayout | undefined>(undefined);
  private pose = signal<Transform>({x: 0, y: 0, scale: 1});
  private drag?: {pointer: number; startX: number; startY: number; x: number; y: number; moved: boolean};
  private fitting = true;
  private signature?: string;
  private retired = false;
  private suppressUntil = 0;
  private dragged = signal(false);
  readonly panning = this.dragged.asReadonly();
  readonly layout = this.geometry.asReadonly();
  readonly transform = computed(() => {
    const {x, y, scale} = this.pose();
    return `translate3d(${x}px,${y}px,0) scale(${scale})`;
  });
  readonly marker = 'research-board-arrow-' + (++markerSequence);
  readonly markerLink = 'url(#' + this.marker + ')';
  readonly aria = computed(() => this.language() === 'en-US' ? 'Research dependency board' : '研究任务依赖看板');
  readonly controls = computed(() => this.language() === 'en-US' ? ['Zoom out', 'Zoom in', 'Fit board'] : ['缩小', '放大', '适应画布']);
  readonly viewBox = computed(() => {
    const l = this.layout(); return l ? `0 0 ${l.width} ${l.height}` : '';
  });
  readonly partial = computed(() => !!this.view()?.partial || !!this.layout()?.diagnostics.unroutedEdges.length);
  readonly edges = computed(() => {
    const permitted = new Set(this.view()?.edges.map(e => e.id));
    return this.layout()?.edges.filter(e => e.routed && permitted.has(e.id)).map(e => ({
      ...e, className: 'research-board-edge ' + (e.kind === 'delegation' ? 'research-board-delegation' : 'research-board-dependency'),
    })) ?? [];
  });
  readonly cards = computed<readonly BoardCardView[]>(() => {
    const view = this.view(), layout = this.layout(), locale = this.language();
    if (!view || !layout) return [];
    const positions = new Map(layout.nodes.map(node => [node.id, node]));
    const en = locale === 'en-US';
    return view.nodes.flatMap(node => {
      const at = positions.get(node.id), task = node.task, main = node.coordinator;
      if (!at || !task && !main) return [];
      const presentation = main ? boardCoordinatorPresentation(main, locale) : boardCardPresentation(task!, view, locale);
      const blockerNames = (task?.blockedBy ?? []).map(id => view.nodes.find(n => n.task?.id === id)?.task?.title).filter((name): name is string => !!name);
      const blockers = blockerNames.length ? (en ? 'Waiting: ' : '等待：') + blockerNames.join('、') : '';
      const complete = !!main && main.todoCounts.total > 0 && main.todoCounts.done === main.todoCounts.total;
      const metrics = presentation.metrics.map(m => ({
        label: m.label, value: m.value, tooltip: m.description + (m.basis === 'turn' ? en ? ' (latest turn)' : '（最近轮）' : m.basis === 'observed' ? en ? ' (observed)' : '（累计观测）' : ''),
      }));
      const target: BoardSelection = main ? {id: main.conversationId, kind: 'coordinator'} : {id: task!.id, kind: 'task'};
      return [{id: node.id, title: node.title, at, presentation, target, className: 'research-board-card ' + (main ? 'coordinator-card phase-' + main.phase : 'state-' + task!.status),
        disabled: !main && !view.canSelectTask, complete, metrics, blockers,
        summaryTooltip: (presentation.summaryTitle ?? '') + '\n' + (presentation.summary ?? ''),
        tooltip: [...presentation.tooltip, ...(blockers ? [blockers] : [])].join('\n'),
        ariaLabel: [node.title, presentation.status, 'TODO ' + presentation.todoCount].join(' · '),
        ring: presentation.todoCount.length <= 5 ? presentation.todoCount : Math.round(presentation.todoFraction * 100) + '%',
        ringValue: String(presentation.todoFraction * 100) + ' 100',
        latest: presentation.latestTurn === undefined ? null : (en ? 'Turn ' : '最近轮 ') + presentation.latestTurn,
        todos: main?.todos.slice(0, 3) ?? [],
      }];
    });
  });
  update(view: BoardGraphProjection, locale: BoardLocale): void {
    const previous = this.view();
    if (this.retired) return;
    if (previous && !this.sameScope(previous, view)) {
      // A new scope requires a new instance. Hide all retired material rather
      // than paint the old project's cards in another project's pane.
      this.retired = true;
      this.geometry.set(undefined);
      this.view.set(undefined);
      return;
    }
    if (previous && view.revision < previous.revision) return;
    this.language.set(locale);
    this.view.set(view);
    this.relayout();
  }
  resize(viewport: Size): void {
    if (!Number.isFinite(viewport.width) || !Number.isFinite(viewport.height)) return;
    this.viewport.set(viewport);
    this.relayout();
  }
  private relayout(): void {
    const view = this.view(), viewport = this.viewport();
    if (!view || viewport.width <= 0 || viewport.height <= 0) return;
    const signature = JSON.stringify([view.nodes.map(n => n.id), view.edges.map(e => [e.id,e.from,e.to,e.kind]), view.coordinatorId]);
    if (signature !== this.signature) {
      this.geometry.set(layoutTopologyForViewport({nodes: view.nodes.map((n, order) => ({id:n.id,width:256,height:176,order})),edges:view.edges,coordinatorId:view.coordinatorId},viewport));
      this.signature = signature;
      this.fitting = true;
    }
    this.place();
  }
  fit(): void { this.fitting = true; this.place(); }
  private place(): void {
    const layout = this.geometry(), v = this.viewport();
    if (!this.fitting || !layout || v.width <= 0 || v.height <= 0) return;
    const scale = clamp(topologyFitScale(v,layout), .08, 1);
    this.pose.set({scale, x: (v.width-layout.width*scale)/2, y: (v.height-layout.height*scale)/2});
  }
  zoomBy(factor: number, x = this.viewport().width/2, y = this.viewport().height/2): void {
    if (!this.geometry() || !Number.isFinite(factor) || factor <= 0) return;
    const old = this.pose(), scale = clamp(old.scale*factor,.08,3), ratio=scale/old.scale;
    this.fitting = false;
    this.pose.set({scale,x:x-(x-old.x)*ratio,y:y-(y-old.y)*ratio});
  }
  wheel(x: number,y: number,delta: number,mode: number): boolean {
    if (!this.geometry()) return false;
    this.zoomBy(Math.exp(-clamp(delta*(mode===1?16:mode===2?this.viewport().height:1),-600,600)*.0015),x,y);
    return true;
  }
  startPan(pointer: number,startX: number,startY: number): void {
    if(this.drag)return;
    const {x,y} = this.pose();
    this.drag={pointer,startX,startY,x,y,moved:false};
  }
  movePan(pointer: number,x: number,y: number): boolean {
    const d=this.drag;if(!d||d.pointer!==pointer)return false;
    const dx=x-d.startX,dy=y-d.startY;
    if(!d.moved&&Math.hypot(dx,dy)<4)return false;
    d.moved=true;this.fitting=false;this.dragged.set(true);
    this.pose.update(old=>({...old,x:d.x+dx,y:d.y+dy}));return true;
  }
  releasePan(pointer: number, now: number): boolean {
    if(this.drag?.pointer!==pointer)return false;
    if(this.drag.moved)this.suppressUntil=now+250;
    this.drag=undefined;this.dragged.set(false);return true;
  }
  key(key: string): boolean {
    if(key==='+'||key==='=')this.zoomBy(1.2);
    else if(key==='-')this.zoomBy(1/1.2);
    else if(key==='Home')this.fit();
    else if(['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(key)){
      this.fitting=false;this.pose.update(old=>({...old,x:old.x+(key==='ArrowLeft'?48:key==='ArrowRight'?-48:0),y:old.y+(key==='ArrowUp'?48:key==='ArrowDown'?-48:0)}));
    } else return false;
    return true;
  }
  select(card: BoardCardView, current: BoardGraphProjection, now: number): BoardSelection | undefined {
    if(now<this.suppressUntil||card.disabled||this.view()!==current||!this.cards().includes(card))return;
    return card.target;
  }
  private sameScope(a:BoardGraphProjection,b:BoardGraphProjection):boolean{return a.projectId===b.projectId&&a.generation===b.generation;}
}
