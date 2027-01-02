import {
  ChangeDetectionStrategy, Component, ElementRef, afterNextRender, effect,
  inject, input, untracked, viewChild,
} from '@angular/core';
import { PanelSplitterComponent } from './panel-splitter.component';
import { WorkbenchLayoutService } from './workbench-layout.service';
import type { WorkbenchMode, WorkbenchSurface } from './layout-state';

@Component({
  selector: 'lit-workbench-layout',
  standalone: true,
  imports: [PanelSplitterComponent],
  providers: [WorkbenchLayoutService],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './workbench-layout.component.html',
  styleUrl: './workbench-layout.component.css',
})
export class WorkbenchLayoutComponent {
  readonly mode = input<WorkbenchMode>('library');
  readonly surface = input<WorkbenchSurface>('fluid');
  readonly hasInspector = input(false);
  /** Assign a different semantic id for another independent layout instance. */
  readonly layoutId = input('lit-workbench');
  readonly leftLabel = input('左侧栏宽度');
  readonly rightLabel = input('右侧栏宽度');
  readonly expandLeft = input('展开左侧栏');
  readonly collapseLeft = input('折叠左侧栏');
  readonly expandRight = input('展开右侧栏');
  readonly collapseRight = input('折叠右侧栏');
  protected readonly layout = inject(WorkbenchLayoutService);
  private readonly body = viewChild.required<ElementRef<HTMLElement>>('body');

  constructor() {
    effect(() => {
      const mode = this.mode();
      const inspector = this.hasInspector();
      untracked(() => this.layout.configure(mode, inspector));
    });
    afterNextRender(() => this.layout.observe(this.body().nativeElement));
  }
}
