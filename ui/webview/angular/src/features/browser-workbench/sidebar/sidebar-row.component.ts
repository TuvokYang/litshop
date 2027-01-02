import { NgTemplateOutlet } from '@angular/common';
import { ChangeDetectionStrategy, Component, input, output } from '@angular/core';
import { Icon } from '../../../shared/icon/icon';
import type { SidebarRow } from './sidebar-store';

/** One native row per stable identity. Disclosure and navigation are sibling
 * hit targets; the row itself paints the single shared hover/selection. */
@Component({
  selector: 'div[litSidebarTreeRow]',
  standalone: true,
  imports: [Icon, NgTemplateOutlet],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './sidebar-row.component.html',
  styleUrl: './sidebar-row.component.css',
  host: {
    '[class]': 'row().outerClass',
    '[class.selected]': 'row().selected && row().tree',
    '[style.--tree-depth]': 'row().visualDepth',
    '[attr.data-tree-depth]': 'row().tree ? row().depth : null',
  },
})
export class SidebarRowComponent {
  readonly row = input.required<SidebarRow>();
  readonly disclosureLabel = input.required<string>();
  readonly downIcon = input.required<string>();
  readonly rightIcon = input.required<string>();
  readonly activate = output<SidebarRow>();
  readonly reference = output<{row:SidebarRow;event:Event}>();
  protected activateRow(event:Event):void{
    const row=this.row();
    if(row.kind==='reference'||row.kind==='reference-child')this.reference.emit({row,event});
    else this.activate.emit(row);
  }
  readonly toggle = output<SidebarRow>();
  readonly rowKey = output<{ row: SidebarRow; event: KeyboardEvent }>();
}
