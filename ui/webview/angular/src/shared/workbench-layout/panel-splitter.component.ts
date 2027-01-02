import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';
import { Icon } from '../icon/icon';
import { WorkbenchLayoutService } from './workbench-layout.service';
import type { PanelEdge } from './layout-state';

@Component({
  selector: 'lit-panel-splitter',
  standalone: true,
  imports: [Icon],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './panel-splitter.component.html',
  styleUrl: './panel-splitter.component.css',
  host: {
    'class': 'browser-sidebar-splitter workbench-panel-splitter',
    '[attr.data-edge]': 'edge()',
    '[attr.data-collapsed]': 'panel().collapsed',
    '[hidden]': '!panel().present',
  },
})
export class PanelSplitterComponent {
  readonly edge = input.required<PanelEdge>();
  readonly controls = input.required<string>();
  readonly label = input.required<string>();
  readonly collapseLabel = input('折叠侧栏');
  readonly expandLabel = input('展开侧栏');
  protected readonly layout = inject(WorkbenchLayoutService);
  protected readonly panel = computed(() => this.layout.geometry()[this.edge()]);
}
