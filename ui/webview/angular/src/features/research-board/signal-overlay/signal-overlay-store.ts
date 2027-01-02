import { DOCUMENT } from '@angular/common';
import { DestroyRef, Injectable, InjectionToken, inject, signal } from '@angular/core';
import { boardSequence, type BoardSignalVisual, type BoardStreamRecord } from '../../../../../src/research-board-events.js';
import type { BoardGraphProjection } from '../../../../../src/research-board-shell.js';
import { decodeHandoffRoute } from '../../../../../src/handoff-presentation.js';
import { routeTopologyEdge, type TopologyLayout } from '../../../../../src/topology-layout.js';
import { sampleSignalPath, signalBubble, type SignalBubble } from './signal-path';

export interface SignalMotionClock {
  now(): number;
  request(callback: (time: number) => void): number;
  cancel(id: number): void;
}
export const SIGNAL_MOTION_CLOCK = new InjectionToken<SignalMotionClock | null>('Signal overlay frame clock', {
  providedIn: 'root',
  factory: () => {
    const win = inject(DOCUMENT).defaultView;
    return win && typeof win.requestAnimationFrame === 'function' ? {
      now: () => win.performance.now(),
      request: callback => win.requestAnimationFrame(callback),
      cancel: id => win.cancelAnimationFrame(id),
    } : null;
  },
});
export interface SignalOverlayFrame {
  readonly eventId: string;
  readonly path: string;
  readonly viewBox: string;
  readonly width: number;
  readonly height: number;
  readonly dotX: number;
  readonly dotY: number;
  readonly bubble: SignalBubble | null;
  readonly summary: string;
  readonly title: string;
}
interface Active {
  readonly signal: BoardSignalVisual;
  readonly layout: TopologyLayout;
  stop(completed: boolean): void;
}

const uuid = (id: unknown): id is string => typeof id === 'string'
  && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id)
  && id !== '00000000-0000-0000-0000-000000000000';
const revision = (value: unknown): value is string => boardSequence(value) && value !== '0';
const routeKey = (route: ReturnType<typeof decodeHandoffRoute>): string =>
  route ? JSON.stringify([route.outputPort, route.inputSlot, route.graphRevision, route.schemaKind,
    route.schemaVersion, route.sourceTurn, route.protocol]) : '';
const sameScope = (a: BoardGraphProjection, b: BoardGraphProjection) =>
  a.projectId === b.projectId && a.generation === b.generation;

/** Exact receipt as produced by projectBoardEvents. No inferred message from
 * dependency, task title, checklist update, or unknown sender. */
export function admittedSignal(record: BoardStreamRecord): BoardSignalVisual | undefined {
  const s = record.signal;
  if (!s || record.id !== 'signal:' + s.eventId || record.taskId !== s.sourceTaskId
    || record.sourceTaskId !== s.sourceTaskId || !uuid(s.eventId)
    || record.coordinatorConversationId !== undefined || record.sourceCoordinatorId !== undefined
    || !uuid(s.projectId) || !uuid(s.sourceTaskId) || !uuid(s.targetTaskId)
    || s.sourceTaskId === s.targetTaskId || !uuid(s.sourceAttemptId)
    || (s.receiveAttemptId !== undefined && !uuid(s.receiveAttemptId))
    || !revision(s.generation) || !revision(s.sourceTaskRevision) || !revision(s.targetTaskRevision)
    || !Number.isSafeInteger(s.revision) || s.revision <= 0
    || typeof s.summary !== 'string' || !s.summary.trim() || Array.from(s.summary).length > 128
    || /[\u0000-\u001f\u007f-\u009f]/u.test(s.summary)
    || record.text !== s.route?.outputPort + ' → ' + s.route?.inputSlot + ' · ' + s.summary
    || !Number.isSafeInteger(record.timeMs) || record.timeMs <= 0 || record.timeMs > 8_640_000_000_000_000
    || typeof record.receiptFingerprint !== 'string' || record.receiptFingerprint.length > 16384) return;
  try {
    const r = JSON.parse(record.receiptFingerprint) as unknown;
    if (!Array.isArray(r) || r.length !== 12 || r[0] !== s.projectId || r[1] !== s.generation || r[2] !== s.eventId
      || !revision(r[3]) || BigInt(s.sourceTaskRevision) > BigInt(r[3]) || BigInt(s.targetTaskRevision) > BigInt(r[3])
      || r[4] !== record.timeMs || r[5] !== s.sourceTaskId || r[6] !== s.sourceTaskRevision
      || r[7] !== s.sourceAttemptId || r[8] !== s.targetTaskId || r[9] !== s.targetTaskRevision || r[10] !== s.summary
      || !routeKey(decodeHandoffRoute(s.route)) || routeKey(decodeHandoffRoute(r[11])) !== routeKey(decodeHandoffRoute(s.route))) return;
    return s;
  } catch { return; }
}

function exactEndpoints(signal: BoardSignalVisual, view: BoardGraphProjection): { from: string; to: string } | undefined {
  if (signal.projectId !== view.projectId || signal.generation !== view.generation || signal.revision !== view.revision) return;
  const source = view.nodes.find(n => n.task?.id === signal.sourceTaskId);
  const target = view.nodes.find(n => n.task?.id === signal.targetTaskId);
  if (!source?.task || !target?.task || source.task.lastAttemptId !== signal.sourceAttemptId
    || !revision(source.task.taskRevision) || BigInt(source.task.taskRevision) < BigInt(signal.sourceTaskRevision)
    || !(target.task.taskRevision === signal.targetTaskRevision && !target.task.lastAttemptId
      || signal.receiveAttemptId && target.task.lastAttemptId === signal.receiveAttemptId
      && revision(target.task.taskRevision) && BigInt(target.task.taskRevision) >= BigInt(signal.targetTaskRevision))) return;
  return { from: source.id, to: target.id };
}

function exactLayout(view: BoardGraphProjection, layout: TopologyLayout): boolean {
  if (!Number.isFinite(layout.width) || layout.width <= 0 || !Number.isFinite(layout.height) || layout.height <= 0
    || layout.nodes.length !== view.nodes.length) return false;
  const nodes = new Set(view.nodes.map(n => n.id));
  const edges = new Map(view.edges.map(e => [e.id, e]));
  return layout.nodes.every(n => nodes.delete(n.id) && [n.x, n.y, n.width, n.height].every(Number.isFinite)
      && n.width > 0 && n.height > 0 && n.x >= 0 && n.y >= 0 && n.x + n.width <= layout.width && n.y + n.height <= layout.height)
    && layout.edges.length === view.edges.length
    && layout.edges.every(edge => {
      const expected = edges.get(edge.id);
      if (!expected || expected.kind !== edge.kind || expected.from !== edge.from || expected.to !== edge.to) return false;
      edges.delete(edge.id);
      return true;
    });
}

@Injectable()
export class SignalOverlayStore {
  private readonly clock = inject(SIGNAL_MOTION_CLOCK);
  private readonly destroy = inject(DestroyRef);
  private readonly frame = signal<SignalOverlayFrame | null>(null);
  private view: BoardGraphProjection | null = null;
  private layout: TopologyLayout | null = null;
  private active: Active | null = null;
  private readonly seen = new Set<string>();
  private reduced = false;
  private visible = true;
  private destroyed = false;
  readonly motion = this.frame.asReadonly();

  constructor() {
    this.destroy.onDestroy(() => {
      this.destroyed = true;
      this.cancel();
      this.seen.clear();
    });
  }

  configure(view: BoardGraphProjection, layout: TopologyLayout, reduced: boolean): void {
    if (this.destroyed) return;
    const prior = this.view;
    if (prior && sameScope(prior, view) && view.revision < prior.revision) {
      if (reduced) { this.reduced = true; this.cancel(); }
      return;
    }
    if (prior && !sameScope(prior, view)) {
      this.cancel();
      this.seen.clear();
    }
    this.view = view;
    this.layout = layout;
    this.reduced = reduced;
    if (this.active && (reduced || this.active.layout !== layout || !exactEndpoints(this.active.signal, view)
      || !exactLayout(view, layout))) this.cancel();
  }

  setVisible(visible: boolean): void {
    this.visible = visible;
    if (!visible) this.cancel();
  }

  cancel(): void { this.active?.stop(false); }

  animate(record: BoardStreamRecord, abort?: AbortSignal): Promise<boolean> {
    const view = this.view, layout = this.layout, clock = this.clock;
    const visual = admittedSignal(record);
    if (!visual || !view || !layout || !clock || this.destroyed || abort?.aborted
      || !exactLayout(view, layout) || this.seen.has(visual.eventId) || this.seen.size >= 8192) return Promise.resolve(false);
    const endpoints = exactEndpoints(visual, view);
    if (!endpoints) return Promise.resolve(false);
    // A real journal event is consumed once in this graph scope, even when
    // animation is intentionally suppressed (e.g. reduced motion).
    this.seen.add(visual.eventId);
    if (this.reduced || !this.visible) return Promise.resolve(false);
    let route;
    try { route = routeTopologyEdge(layout, { id: record.id, ...endpoints, kind: 'communication' }); }
    catch { return Promise.resolve(false); }
    if (!route.routed || !route.path) return Promise.resolve(false);
    const path = sampleSignalPath(route.path);
    if (!path) return Promise.resolve(false);

    this.cancel();
    const duration = Math.min(1400, Math.max(640, path.length * 2));
    const start = clock.now();
    const summary = Array.from(visual.summary).slice(0, 30).join('');
    const title = visual.route.outputPort + ' → ' + visual.route.inputSlot + ' · ' + visual.summary;
    const paint = (fraction: number) => {
      const p = path.pointAt(fraction);
      this.frame.set({
        eventId: visual.eventId, path: route.path, viewBox: `0 0 ${layout.width} ${layout.height}`,
        width: layout.width, height: layout.height, dotX: p.x, dotY: p.y,
        bubble: signalBubble(p, path.length, layout.width, layout.height, layout.nodes), summary, title,
      });
    };
    return new Promise<boolean>(resolve => {
      let id: number | undefined;
      let done = false;
      const stop = (completed: boolean) => {
        if (done) return;
        done = true;
        if (id !== undefined) clock.cancel(id);
        abort?.removeEventListener('abort', onAbort);
        if (this.active === active) {
          this.active = null;
          this.frame.set(null);
        }
        resolve(completed);
      };
      const onAbort = () => stop(false);
      const active: Active = { signal: visual, layout, stop };
      const tick = (time: number) => {
        if (done || this.active !== active || abort?.aborted || this.destroyed) { stop(false); return; }
        const fraction = Math.max(0, Math.min(1, (time - start) / duration));
        paint(fraction);
        // Keep the exact target point for one presented frame before
        // retiring it; otherwise batched signal writes can erase arrival.
        if (fraction >= 1) id = clock.request(() => stop(true));
        else id = clock.request(tick);
      };
      this.active = active;
      abort?.addEventListener('abort', onAbort, { once: true });
      if (abort?.aborted) { stop(false); return; }
      paint(0);
      id = clock.request(tick);
    });
  }
}
