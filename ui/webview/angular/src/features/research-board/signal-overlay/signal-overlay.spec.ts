import { TestBed, type ComponentFixture } from '@angular/core/testing';
import { afterEach, describe, expect, it } from 'vitest';
import { decodeBoardEventBatch, projectBoardEvents, type BoardStreamRecord } from '../../../../../src/research-board-events.js';
import type { BoardGraphProjection } from '../../../../../src/research-board-shell.js';
import { layoutTopology, routeTopologyEdge, type TopologyLayout } from '../../../../../src/topology-layout.js';
import { BoardSignalOverlayComponent } from './signal-overlay.component';
import { SIGNAL_MOTION_CLOCK, SignalOverlayStore, admittedSignal, type SignalMotionClock } from './signal-overlay-store';
import { sampleSignalPath, signalBubble } from './signal-path';

const projectId = '11111111-1111-4111-8111-111111111111';
const sourceId = '22222222-2222-4222-8222-222222222222';
const targetId = '33333333-3333-4333-8333-333333333333';
const sourceAttempt = '44444444-4444-4444-8444-444444444444';
const receiveAttempt = '55555555-5555-4555-8555-555555555555';
const eventId = '66666666-6666-4666-8666-666666666666';

function projection(viewRevision = 9): BoardGraphProjection {
  return {
    projectId, generation: '1', revision: viewRevision, title: '研究', partial: false, canSelectTask: true,
    nodes: [
      { id: 'task:' + sourceId, title: '执行', task: { id: sourceId, title: '执行', status: 'running',
        lastAttemptId: sourceAttempt, taskRevision: '4', todoCounts: { done: 0, total: 1 } } },
      { id: 'task:' + targetId, title: '校验', task: { id: targetId, title: '校验', status: 'running',
        lastAttemptId: receiveAttempt, taskRevision: '6', todoCounts: { done: 0, total: 1 } } },
    ],
    edges: [],
  };
}
function graph(view: BoardGraphProjection): TopologyLayout {
  return layoutTopology({ nodes: view.nodes.map(n => ({ id: n.id, width: 230, height: 144 })), edges: view.edges, options: { rowGap: 100 } });
}
function record(view: BoardGraphProjection): BoardStreamRecord {
  // Real decoder + journal projection, not a fabricated signal receipt.
  const batch = decodeBoardEventBatch({
    projectId: view.projectId, generation: view.generation, revision: view.revision,
    afterSequence: '0', highWaterSequence: '9', discardedThrough: '0', historyGap: false, events: [],
    signals: [{
      eventId, sequence: '9', generation: view.generation, timeMs: 1700000000000,
      sourceTaskId: sourceId, sourceTaskRevision: '3', sourceAttemptId: sourceAttempt,
      targetTaskId: targetId, targetTaskRevision: '5', receiveAttemptId: receiveAttempt,
      summary: '执行结果已提交，等待校验。<b>literal</b>',
      route: { outputPort: 'results', inputSlot: 'verify', graphRevision: '2', schemaKind: 1, schemaVersion: 1, sourceTurn: '5', protocol: 'native' },
    }],
  });
  if (!batch) throw Error('Invalid fixture receipt');
  const rows = projectBoardEvents(batch, view, 'zh-CN');
  if (!rows?.[0]?.signal) throw Error('No real admitted visual in fixture');
  return rows[0];
}

class Clock implements SignalMotionClock {
  private time = 0;
  private next = 0;
  private readonly callbacks = new Map<number, (time: number) => void>();
  now(): number { return this.time; }
  request(callback: (time: number) => void): number { this.callbacks.set(++this.next, callback); return this.next; }
  cancel(id: number): void { this.callbacks.delete(id); }
  step(delta: number): void {
    this.time += delta;
    const callbacks = [...this.callbacks.values()];
    this.callbacks.clear();
    for (const callback of callbacks) callback(this.time);
  }
  count(): number { return this.callbacks.size; }
}

describe('admitted A2A signal overlay', () => {
  afterEach(() => TestBed.resetTestingModule());
  function setup() {
    const clock = new Clock();
    TestBed.configureTestingModule({ providers: [SignalOverlayStore, { provide: SIGNAL_MOTION_CLOCK, useValue: clock }] });
    const store = TestBed.inject(SignalOverlayStore);
    const view = projection(), layout = graph(view);
    store.configure(view, layout, false);
    return { store, clock, view, layout };
  }

  it('uses the real cubic route, starts and progresses in source→target direction without layout changes', async () => {
    const { store, clock, view, layout } = setup();
    const event = record(view);
    const expected = routeTopologyEdge(layout, { id: event.id, from: 'task:' + sourceId, to: 'task:' + targetId, kind: 'communication' });
    expect(expected.routed).toBe(true);
    const before = JSON.stringify(layout);
    const completed = store.animate(event);
    const frame = store.motion()!;
    expect(frame.eventId).toBe(eventId);
    expect(frame.path).toBe(expected.path);
    expect(frame.path).not.toContain('L');
    expect(frame.dotX).toBeCloseTo(expected.sourcePort!.x);
    expect(frame.dotY).toBeCloseTo(expected.sourcePort!.y);
    clock.step(320);
    const middle = store.motion()!;
    expect([middle.dotX, middle.dotY]).not.toEqual([frame.dotX, frame.dotY]);
    expect(middle.bubble).not.toBeNull();
    if (middle.bubble) {
      const bubble = middle.bubble;
      expect(layout.nodes.some(n => bubble.x < n.x + n.width && bubble.x + bubble.width > n.x
        && bubble.y < n.y + n.height && bubble.y + bubble.height > n.y)).toBe(false);
    }
    expect(JSON.stringify(layout)).toBe(before);
    clock.step(2000);
    expect(store.motion()?.dotX).toBeCloseTo(expected.targetPort!.x);
    expect(store.motion()?.dotY).toBeCloseTo(expected.targetPort!.y);
    clock.step(16);
    expect(await completed).toBe(true);
    expect(store.motion()).toBeNull();
    expect(clock.count()).toBe(0);
    expect(await store.animate(event)).toBe(false);
  });

  it('rejects stale attempt/revision, changed fingerprint, fake source, and mismatched geometry', async () => {
    const { store, view, layout } = setup();
    const event = record(view);
    expect(admittedSignal(event)?.sourceTaskId).toBe(sourceId);
    expect(await store.animate({ ...event, receiptFingerprint: '[]' })).toBe(false);
    expect(await store.animate({ ...event, taskId: targetId })).toBe(false);
    expect(await store.animate({ ...event, signal: { ...event.signal!, revision: 8 } })).toBe(false);
    expect(await store.animate({ ...event, signal: { ...event.signal!, sourceAttemptId: receiveAttempt } })).toBe(false);
    expect(await store.animate({ ...event, signal: { ...event.signal!, receiveAttemptId: sourceAttempt } })).toBe(false);
    store.configure(view, { ...layout, nodes: layout.nodes.slice(1) }, false);
    expect(await store.animate(event)).toBe(false);
    expect(store.motion()).toBeNull();
  });

  it('cancels the active animation on view revision/geometry change or abort, never replays it', async () => {
    const { store, clock, view, layout } = setup();
    const event = record(view);
    const completed = store.animate(event);
    clock.step(100);
    expect(store.motion()).not.toBeNull();
    store.configure(projection(10), layout, false);
    expect(await completed).toBe(false);
    expect(store.motion()).toBeNull();
    expect(clock.count()).toBe(0);
    store.configure(projection(10), layout, false);
    expect(await store.animate(record(projection(10)))).toBe(false); // same journal id
    const newEvent = { ...record(projection(10)), id: 'signal:77777777-7777-4777-8777-777777777777' };
    expect(await store.animate(newEvent)).toBe(false); // mismatched exact receipt
    // A fresh graph scope must cancel, not carry over the old dot.
    const other = { ...projection(1), generation: '2' };
    store.configure(other, graph(other), false);
    const abort = new AbortController();
    const later = store.animate(record(other), abort.signal);
    expect(store.motion()).not.toBeNull();
    abort.abort();
    expect(await later).toBe(false);
    expect(clock.count()).toBe(0);
  });

  it('respects reduced motion and invisibility; skips unsafe routes rather than inventing a straight arrow', async () => {
    const { store, view, layout } = setup();
    store.configure(view, layout, true);
    expect(await store.animate(record(view))).toBe(false);
    store.configure(view, layout, false);
    expect(await store.animate(record(view))).toBe(false);
    expect(store.motion()).toBeNull();
    expect(sampleSignalPath('M0 0 L50 50')).toBeUndefined();
    expect(sampleSignalPath('M0 0 C0 0 0 0 0 0')).toBeUndefined();
    expect(signalBubble({ x: 20, y: 20 }, 200, 30, 30, [])).toBeNull();
  });
});

describe('Angular signal overlay projection', () => {
  let fixture: ComponentFixture<BoardSignalOverlayComponent>;
  afterEach(() => fixture?.destroy());
  it('renders only admitted path/dot and inert summary; removes them on abort', async () => {
    const clock = new Clock(), view = projection(), layout = graph(view);
    await TestBed.configureTestingModule({
      imports: [BoardSignalOverlayComponent],
      providers: [{ provide: SIGNAL_MOTION_CLOCK, useValue: clock }],
    }).compileComponents();
    fixture = TestBed.createComponent(BoardSignalOverlayComponent);
    fixture.componentRef.setInput('projection', view);
    fixture.componentRef.setInput('layout', layout);
    fixture.detectChanges();
    await fixture.whenStable();
    expect(fixture.nativeElement.querySelector('svg')).toBeNull();
    const abort = new AbortController();
    const result = fixture.componentInstance.animate(record(view), abort.signal);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('svg path')?.getAttribute('d')).toContain('C');
    expect(fixture.nativeElement.querySelector('svg circle')).not.toBeNull();
    expect(fixture.nativeElement.querySelector('b')).toBeNull();
    expect(fixture.nativeElement.getAttribute('aria-hidden')).toBe('true');
    abort.abort();
    expect(await result).toBe(false);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('svg')).toBeNull();
  });
});
