import { computed, Injectable, inject, signal } from '@angular/core';
import type { CommandEnvelope, ResearchSnapshot } from '../../../../src/contracts.js';
import { projectBoardProjection } from '../../../../src/research-board-shell.js';
import type { BoardSelection } from '../research-board/research-graph-store';
import type { MenuAction, MenuAvailability } from '../../shared/workbench-chrome/menubar-store';
import { BrowserWorkbenchStore } from './browser-workbench-store';

/** UI projection and exact event routing for one read-only workbench scope.
 * No calculation or authorization is performed by its Angular templates. */
@Injectable()
export class WorkbenchPresentation {
  private readonly workbench = inject(BrowserWorkbenchStore);
  private readonly inspector = signal(true);
  readonly inspectorVisible = this.inspector.asReadonly();
  readonly rail = computed(() => {
    const english = this.workbench.locale() === 'en-US', mode = this.workbench.mode();
    return [
      { mode: 'library' as const, label: english ? 'Library' : '文献', icon: 'icons/library.svg', active: mode === 'library' },
      { mode: 'research' as const, label: english ? 'Research' : '研究', icon: 'icons/research.svg', active: mode === 'research' },
    ];
  });
  readonly menu = computed<MenuAvailability>(() => this.workbench.menuAvailability());
  readonly sidebar = this.workbench.sidebarProjection;
  readonly board = computed(() => {
    const p = this.workbench.project(), s = this.workbench.projectSnapshot();
    return p && s ? projectBoardProjection(p, s, this.workbench.coordinator() ?? undefined) : undefined;
  });
  readonly researchSnapshot = computed<ResearchSnapshot | null>(() => {
    const message = this.workbench.researchMessage();
    return message?.type === 'research.snapshot' ? message.snapshot : null;
  });
  readonly researchHistory = computed(() => this.workbench.researchView() === 'coordinator' ? this.workbench.coordinatorHistory() : this.workbench.taskHistory());
  readonly researchCoordinator = computed(() => this.workbench.researchView() === 'coordinator' ? this.workbench.coordinator() : null);
  readonly surface = computed(() => this.workbench.mode() === 'library' ? 'fluid' as const : this.workbench.researchView() === 'board' ? 'board' as const : 'dialogue' as const);
  menuAction(action: MenuAction): void {
    if (!this.menu().actions.includes(action)) return;
    if (action === 'library' || action === 'research') void this.workbench.switchMode(action);
    else if (action === 'inspector' && this.workbench.mode() === 'library') this.inspector.update(value => !value);
  }
  selectGraph(selection: BoardSelection): void {
    const board = this.board();
    if (!board) return;
    if (selection.kind === 'coordinator' && board.coordinatorId === 'coordinator:' + selection.id) void this.workbench.selectCoordinator();
    else if (selection.kind === 'task' && board.canSelectTask && this.workbench.projectSnapshot()?.progress?.tasks?.some(row=>row.id === selection.id)) void this.workbench.selectTask(selection.id);
  }
  command(epoch: number, intent: CommandEnvelope): boolean { return this.workbench.researchIntent(intent, epoch); }
}
