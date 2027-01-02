import { NgTemplateOutlet } from '@angular/common';
import { ChangeDetectionStrategy, Component, inject, input } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { Icon } from '../../shared/icon/icon';
import { LibraryStore, type LibraryListPresentation } from './library-store';

@Component({
  selector: 'section[litLibraryList]',
  standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [FormsModule, NgTemplateOutlet, Icon],
  host: { class: 'lib-table shared-library-list' },
  templateUrl: './library-list.html',
})
export class LibraryList {
  readonly list = input.required<LibraryListPresentation>();
  protected readonly store = inject(LibraryStore);
}
