import {
  ChangeDetectionStrategy, Component, ElementRef, afterNextRender, effect, inject, input,
  output, untracked, viewChild,
} from '@angular/core';
import { Icon, IconButton } from '../../../shared/icon/icon';
import { SidebarRowComponent } from './sidebar-row.component';
import { BrowserSidebarStore, type SidebarIntent, type SidebarProjection,type SidebarReferenceActivation } from './sidebar-store';

@Component({
  selector: 'lit-workbench-sidebar',
  standalone: true,
  imports: [SidebarRowComponent, Icon, IconButton],
  providers: [BrowserSidebarStore],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './workbench-sidebar.component.html',
  styleUrl: './workbench-sidebar.component.css',
})
export class WorkbenchSidebarComponent {
  readonly projection = input.required<SidebarProjection>();
  readonly sidebarId = input('browser-sidebar');
  readonly intent = output<SidebarIntent>();
  readonly reference = output<SidebarReferenceActivation>();
  protected readonly store = inject(BrowserSidebarStore);
  private readonly tree = viewChild.required<ElementRef<HTMLElement>>('tree');

  constructor() {
    effect(() => {
      const projection = this.projection();
      untracked(() => this.store.receive(projection));
    });
    afterNextRender(() => this.store.observe(this.tree().nativeElement));
  }

  protected emitReference(activation:SidebarReferenceActivation|undefined):void{if(activation)this.reference.emit(activation);}

  protected emit(intent: SidebarIntent | undefined): void {
    if (intent) this.intent.emit(intent);
  }
}
