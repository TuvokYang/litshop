import { ChangeDetectionStrategy, Component, inject, type OnInit } from '@angular/core';
import { LibraryPanel } from '../features/library/library-panel';
import { LibraryOwner } from '../core/library-owner';

@Component({
  selector: 'lit-app',
  standalone: true,
  imports: [LibraryPanel],
  providers: [LibraryOwner],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './app.html',
})
export class App implements OnInit {
  protected readonly owner = inject(LibraryOwner);
  ngOnInit(): void { this.owner.start(); }
}
