import {
  ChangeDetectionStrategy, Component, ElementRef, afterRenderEffect, inject, viewChild, type OnInit,
} from '@angular/core';
import { FormsModule } from '@angular/forms';
import { Icon, IconButton } from '../../shared/icon/icon';
import { MessageBody } from '../../shared/message-content/message-body';
import { IndependentChatStore } from './independent-chat-store';

@Component({
  selector: 'lit-independent-chat',
  standalone: true,
  imports: [FormsModule, Icon, IconButton, MessageBody],
  providers: [IndependentChatStore],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './independent-chat.component.html',
  styleUrl: './independent-chat.component.css',
})
export class IndependentChatComponent implements OnInit {
  protected readonly store = inject(IndependentChatStore);
  private readonly conversation = viewChild<ElementRef<HTMLElement>>('conversation');
  constructor() {
    afterRenderEffect(() => {
      const viewport = this.conversation()?.nativeElement;
      const generation = this.store.view().renderGeneration;
      if (viewport) this.store.reconcileScroll(viewport, generation);
    });
  }
  ngOnInit(): void { this.store.start(); }
}
