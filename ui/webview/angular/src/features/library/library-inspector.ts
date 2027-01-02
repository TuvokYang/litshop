import { afterNextRender, ChangeDetectionStrategy, Component, ElementRef, inject, Injector, input, viewChild, viewChildren } from '@angular/core';
import { Icon } from '../../shared/icon/icon';
import { LibraryStore, type LibraryInspectorPresentation } from './library-store';

@Component({
  selector: 'aside[litLibraryInspector]', standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush, imports: [Icon],
  host: {
    class: 'inspector shared-library-inspector',
    '(document:pointerdown)': 'outside($event)',
  },
  templateUrl: './library-inspector.html',
})
export class LibraryInspector {
  readonly inspector = input.required<LibraryInspectorPresentation>();
  protected readonly store = inject(LibraryStore);
  private readonly injector = inject(Injector);
  private readonly trigger = viewChild<ElementRef<HTMLButtonElement>>('trigger');
  private readonly options = viewChildren<ElementRef<HTMLButtonElement>>('optionButton');
  private readonly menu = viewChild<ElementRef<HTMLElement>>('menuRoot');

  protected toggle(): void {
    this.store.toggleMenu(this.inspector().source);
    if (this.store.menuOpen()) afterNextRender(() => {
      this.options()[0]?.nativeElement.focus({preventScroll: true});
    }, {injector: this.injector});
  }
  protected dismiss(event: Event): void {
    if (!this.store.menuOpen()) return;
    event.preventDefault();
    event.stopPropagation();
    this.store.closeMenu();
    this.trigger()?.nativeElement.focus({preventScroll: true});
  }
  protected outside(event: Event): void {
    if (this.store.menuOpen() && !this.menu()?.nativeElement.contains(event.target as Node | null)) this.store.closeMenu();
  }
  protected moveFocus(event: KeyboardEvent): void {
    const controls = this.options();
    if (!controls.length) return;
    const at = controls.findIndex(entry => entry.nativeElement === event.target);
    let next: number;
    switch (event.key) {
      case 'Home': next = 0; break;
      case 'End': next = controls.length - 1; break;
      case 'ArrowDown': next = (at + 1) % controls.length; break;
      case 'ArrowUp': next = (at - 1 + controls.length) % controls.length; break;
      default: return;
    }
    event.preventDefault();
    controls[next]?.nativeElement.focus({preventScroll: true});
  }
  protected leave(event: FocusEvent): void {
    if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node | null)) this.store.closeMenu();
  }
}
