import { Component, signal } from '@angular/core';
import { TestBed, type ComponentFixture } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ResearchProject, BrowserCapabilities, IndependentChatSummary } from '../../../../../src/browser-host.js';
import type { ResearchSnapshot } from '../../../../../src/contracts.js';
import type { CoordinatorSnapshot } from '../../../../../src/coordinator-presentation.js';
import { BrowserSidebarStore, type SidebarIntent, type SidebarProjection } from './sidebar-store';
import { WorkbenchSidebarComponent } from './workbench-sidebar.component';

const project: ResearchProject = { id: 'project-a', generation: '7', name: '研究 A' };
const second: ResearchProject = { id: 'project-b', generation: '1', name: '研究 B' };
const capabilities: BrowserCapabilities = {
  version: 1, readOnly: true, library: true, researchProgress: true,
  independentChatRead: true, independentChatCreate: true, sealedResearchResultList: true,
};
const chat: IndependentChatSummary = {
  id: 'chat-a', title: '独立对话', revision: '9', messageCount: 2, workspaceReady: true,
};
const snapshot = (): ResearchSnapshot => ({
  projectId: project.id, taskId: project.id, revision: 12, taskTitle: project.name,
  status: 'running', todos: [], messages: [], canSend: false, canStop: false, canAttach: false,
  queueModes: [], queue: [], attachments: [],
  progress: {
    projectGeneration: project.generation, selection: 'project', projectTitle: project.name,
    taskCounts: { done: 1, total: 2 }, todoCounts: { done: 1, total: 3 },
    transcriptAvailable: false, canSelectTask: true, hasMoreTasks: true,
    tasks: [
      { id: 'task-a', title: '任务 A 原始', permanentTitle: '执行核对', status: 'running', actualAgent: { name: 'Recorded executor', role: 'executor' }, todoCounts: { done: 1, total: 3 } },
      { id: 'task-b', parentId: 'task-a', title: '任务 B', status: 'completed', todoCounts: { done: 2, total: 2 } },
    ],
  },
});
const coordinator = (): CoordinatorSnapshot => ({
  projectId: project.id, generation: project.generation, viewRevision: 12,
  main: {
    conversationId: 'coordinator-a', revision: '3', phase: 'active', name: '协调器', title: '协调任务',
    todoCounts: { done: 2, total: 5 }, todos: [], delegations: [], hasMoreDelegations: false,
  },
});
const projection = (): SidebarProjection => ({
  epoch: 5, mode: 'research', locale: 'zh-CN', capabilities,
  projectPage: { projects: [project, second], hasMore: true }, project,
  projectSnapshot: snapshot(), coordinator: coordinator(), selectedTask: 'task-b',
  chatPage: { chats: [chat], hasMore: true, nextBefore: 'cursor-a' },
});

describe('BrowserSidebarStore exact owner projection', () => {
  let store: BrowserSidebarStore;
  beforeEach(() => {
    TestBed.configureTestingModule({ providers: [BrowserSidebarStore] });
    store = TestBed.inject(BrowserSidebarStore);
    store.receive(projection());
  });
  afterEach(() => TestBed.resetTestingModule());

  it('shows only actual project counts, exact one coordinator, descendant depth and loaded conversations', () => {
    const view = store.view()!;
    expect(view.research.map(r => [r.kind, r.title, r.depth, r.count])).toEqual([
      ['project', '研究 A', 0, '1/2'],
      ['coordinator', '协调任务', 1, '2/5'],
      ['task', '执行核对', 1, '1/3'],
      ['task', '任务 B', 2, '2/2'],
      ['project', '研究 B', 0, undefined],
    ]);
    expect(view.research.filter(r => r.selected).map(r => r.kind)).toEqual(['project', 'task']);
    expect(view.research.find(r => r.title === '执行核对')?.iconSrc).toBe('./icons/agent-executor.svg');
    expect(view.research.find(r => r.title === '任务 B')?.iconSrc).toBe('./icons/list.svg');
    expect(view.chats[0]?.title).toBe('独立对话');
    expect(view.moreChats).toEqual({ epoch: 5, kind: 'more-chats', cursor: 'cursor-a' });
    expect(view.moreProjectRecords).toBe(true);
    expect(view.moreTaskRecords).toBe(true);
  });

  it('fences stale task actions by owner epoch/project generation/view revision/capability', () => {
    const old = store.view()!.research.find(r => r.kind === 'task')!;
    expect(store.activate(old)).toMatchObject({ epoch: 5, kind: 'select-task', taskId: 'task-a', viewRevision: 12 });
    store.receive({ ...projection(), projectSnapshot: { ...snapshot(), revision: 13 } });
    expect(store.activate(old)).toBeUndefined();
    expect(store.view()!.research.filter(r => r.kind === 'coordinator')).toHaveLength(0);
    const current = store.view()!.research.find(r => r.kind === 'task')!;
    store.receive({ ...projection(), epoch: 6, projectSnapshot: { ...snapshot(), revision: 13 } });
    expect(store.activate(current)).toBeUndefined();
    store.receive({ ...projection(), projectSnapshot: { ...snapshot(), progress: { ...snapshot().progress!, canSelectTask: false } } });
    expect(store.view()!.research.find(r => r.kind === 'task')?.intent).toBeUndefined();
    store.receive({ ...projection(), project: { ...project, generation: '8' }, projectPage: { projects: [{ ...project, generation: '8' }], hasMore: false } });
    expect(store.view()!.research.filter(r => r.kind === 'task' || r.kind === 'coordinator')).toHaveLength(0);
  });

  it('preserves task and project disclosure on polling, then clears branch state on new exact scope', () => {
    const parent = store.view()!.research.find(r => r.kind === 'task')!;
    store.toggleRow(parent, false);
    expect(store.view()!.research.filter(r => r.kind === 'task')).toHaveLength(1);
    store.receive(projection());
    expect(store.view()!.research.filter(r => r.kind === 'task')).toHaveLength(1);
    store.receive({ ...projection(), epoch: 6 });
    expect(store.view()!.research.filter(r => r.kind === 'task')).toHaveLength(2);
    const active = store.view()!.research[0]!;
    store.toggleRow(active, false);
    expect(store.view()!.research.map(r => r.kind)).toEqual(['project', 'project']);
    expect(store.toggleRow(store.view()!.research[1]!, true)).toEqual({ epoch: 6, kind: 'select-project', project: second });
  });

  it('shows only capability-authorized library roots, no fake classification or create/page authority', () => {
    store.receive({ epoch: 1, mode: 'library', locale: 'zh-CN', resultRoot: true, resultUnverified: 4, capabilities });
    expect(store.view()!.library.map(r => r.title)).toEqual(['我的文献', '研究成果']);
    expect(store.view()!.unverified).toBe('本页未核验成果：4');
    const oldResult = store.view()!.library[1]!;
    store.receive({ epoch: 1, mode: 'library', locale: 'zh-CN', capabilities: { ...capabilities, sealedResearchResultList: undefined } });
    expect(store.activate(oldResult)).toBeUndefined();
    expect(store.view()!.library.map(r => r.title)).toEqual(['我的文献']);
    store.receive({ ...projection(), chatPage: { chats: [chat], hasMore: true } });
    expect(store.view()!.moreChats).toBeUndefined();
    expect(store.view()!.moreChatRecords).toBe(true);
  });
});

@Component({
  standalone: true,
  imports: [WorkbenchSidebarComponent],
  template: `<lit-workbench-sidebar [projection]="data()" (intent)="messages.push($event)" />`,
})
class Host {
  readonly data = signal(projection());
  readonly messages: SidebarIntent[] = [];
}
describe('WorkbenchSidebarComponent actual interaction', () => {
  let fixture: ComponentFixture<Host>;
  let store: BrowserSidebarStore;
  let root: HTMLElement;
  async function settle(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
    fixture.detectChanges();
  }
  beforeEach(async () => {
    await TestBed.configureTestingModule({ imports: [Host] }).compileComponents();
    fixture = TestBed.createComponent(Host);
    fixture.detectChanges();
    const child = fixture.debugElement.query(By.directive(WorkbenchSidebarComponent));
    store = child.injector.get(BrowserSidebarStore);
    root = child.nativeElement;
    await settle();
    store.measure(508);
    await settle();
  });
  afterEach(() => { fixture.destroy(); vi.restoreAllMocks(); });

  function button(label: string): HTMLButtonElement {
    return root.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
  }
  it('keeps native focused row on polling, sends exact intent, and whole-heading toggles independently', async () => {
    const task = button('任务 B');
    task.focus();
    fixture.componentInstance.data.set(projection());
    await settle();
    expect(button('任务 B')).toBe(task);
    expect(root.ownerDocument.activeElement).toBe(task);
    task.click();
    expect(fixture.componentInstance.messages.at(-1)).toMatchObject({ kind: 'select-task', taskId: 'task-b', viewRevision: 12 });
    button('研究').click();
    await settle();
    expect(button('研究').getAttribute('aria-expanded')).toBe('false');
    expect(root.querySelector<HTMLElement>('#browser-sidebar-research')!.hidden).toBe(true);
    expect(root.querySelector<HTMLElement>('#browser-sidebar-chats')!.hidden).toBe(false);
    button('研究').click();
    await settle();
    button('执行核对').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true, cancelable: true }));
    await settle();
    expect(root.querySelector('button[aria-label="任务 B"]')).toBeNull();
    button('执行核对').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true }));
    await settle();
    expect(root.querySelector('button[aria-label="任务 B"]')).not.toBeNull();
    button('新建对话').click();
    expect(fixture.componentInstance.messages.at(-1)).toEqual({ epoch: 5, kind: 'create-chat' });
  });
  it('shows exact native current-page controls only for a native paging projection and replaces the visible index', async () => {
    expect(root.querySelector('.browser-project-pages')).toBeNull();
    const caps={...capabilities,researchPagination:true as const};
    fixture.componentInstance.data.set({...projection(),capabilities:caps,projectPaging:{depth:0,nextToken:'native-cursor'}});
    await settle();
    const buttons=()=>Array.from(root.querySelectorAll<HTMLButtonElement>('.browser-project-pages button'));
    expect(buttons().map(b=>b.textContent?.trim())).toEqual(['下一页']);
    buttons()[0]!.click();
    expect(fixture.componentInstance.messages.at(-1)).toEqual({epoch:5,kind:'more-projects',cursor:'native-cursor',depth:0});
    fixture.componentInstance.data.set({...projection(),epoch:6,capabilities:caps,projectPage:{projects:[second],hasMore:false},project:undefined,projectSnapshot:undefined,coordinator:undefined,selectedTask:undefined,projectPaging:{depth:1}});
    await settle();
    expect(buttons().map(b=>b.textContent?.trim())).toEqual(['上一页']);
    expect(root.querySelector('button[aria-label="研究 A"]')).toBeNull();
    expect(button('研究 B')).not.toBeNull();
    buttons()[0]!.click();
    expect(fixture.componentInstance.messages.at(-1)).toEqual({epoch:6,kind:'previous-projects',depth:1});
  });
  it('uses horizontal native separator, bounds pointer and keyboard changes, and keeps actual section ratio through poll', async () => {
    const splitter = root.querySelector<HTMLElement>('[role="separator"]')!;
    expect(splitter.getAttribute('aria-orientation')).toBe('horizontal');
    expect(splitter.getAttribute('aria-valuenow')).toBe('50');
    splitter.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true }));
    await settle();
    expect(splitter.getAttribute('aria-valuenow')).toBe(splitter.getAttribute('aria-valuemax'));
    splitter.dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true, cancelable: true }));
    await settle();
    expect(splitter.getAttribute('aria-valuenow')).toBe(splitter.getAttribute('aria-valuemin'));
    const capture = vi.fn(), release = vi.fn();
    Object.defineProperties(splitter, {
      setPointerCapture: { value: capture, configurable: true },
      releasePointerCapture: { value: release, configurable: true },
      hasPointerCapture: { value: () => true, configurable: true },
    });
    function pointer(name: string, y: number, id: number): void {
      const event = new MouseEvent(name, { clientY: y, button: 0, bubbles: true, cancelable: true });
      Object.defineProperty(event, 'pointerId', { value: id });
      Object.defineProperty(event, 'isPrimary', { value: true });
      splitter.dispatchEvent(event);
    }
    pointer('pointerdown', 80, 7);
    pointer('pointermove', 260, 8);
    await settle();
    expect(splitter.getAttribute('aria-valuenow')).toBe(splitter.getAttribute('aria-valuemin'));
    pointer('pointermove', 260, 7);
    await settle();
    const changed = splitter.getAttribute('aria-valuenow');
    expect(changed).not.toBe(splitter.getAttribute('aria-valuemin'));
    fixture.componentInstance.data.set(projection());
    await settle();
    expect(root.querySelector('[role="separator"]')).toBe(splitter);
    expect(splitter.getAttribute('aria-valuenow')).toBe(changed);
    pointer('pointercancel', 260, 7);
    expect(capture).toHaveBeenCalledWith(7);
    expect(release).toHaveBeenCalledWith(7);
    button('对话').click();
    await settle();
    expect(splitter.hidden).toBe(true);
  });
});
