import { DOCUMENT, isPlatformBrowser } from '@angular/common';
import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  ElementRef,
  PLATFORM_ID,
  afterRenderEffect,
  computed,
  inject,
  input,
  signal,
  output,
  viewChild,
} from '@angular/core';

export type ModalCloseReason = 'apply' | 'cancel' | 'close' | 'escape' | 'backdrop' | 'external';
export type ModalSize = 'compact' | 'regular' | 'wide' | 'statistics';

/**
 * Modal shell, not an application service. A parent owns its transaction and
 * projected form, and listens to one terminal reason. Only native dialog
 * lifecycle operations are imperative; the title, actions, and content are
 * Angular bindings. A floating reading assistant is deliberately NOT a modal.
 */
@Component({
  selector: 'lit-modal',
  standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './modal.component.html',
  styleUrl: './modal.component.css',
})
export class ModalComponent {
  /**
   * Owner-controlled signal input and typed change event support [(open)].
   * Do not overwrite the bound input on dismissal: if a parent immediately
   * reopens in the same render turn, Angular may coalesce false→true and
   * never reapply the unchanged true value to a mutated model().
   */
  readonly open = input(false);
  readonly openChange = output<boolean>();
  readonly title = input.required<string>();
  readonly size = input<ModalSize>('regular');
  /** Pixel x of the conversation area's centre; absent = viewport centre. */
  readonly centerX = input<number | null>(null);
  readonly resolvedCenterX = computed(() => {
    const x = this.centerX();
    return x !== null && Number.isFinite(x) ? x + 'px' : null;
  });
  /** Optional measured vertical center for an anchored modal. Default unchanged. */
  readonly centerY = input<number | null>(null);
  readonly resolvedCenterY = computed(() => {
    const y = this.centerY();
    return y !== null && Number.isFinite(y) ? y + 'px' : null;
  });
  readonly describedBy = input<string | null>(null);
  readonly closeLabel = input('关闭');
  readonly cancelLabel = input('取消');
  readonly applyLabel = input('应用');
  readonly showClose = input(true);
  readonly showCancel = input(true);
  readonly showApply = input(true);
  readonly showFooter = input(true);
  readonly applyDisabled = input(false);
  /** Explicit exceptional state: prevent user dismissal during an indivisible
   * operation. The parent can still close by setting open=false. Do not set
   * busy for tasks whose cancel/close actions must remain available. */
  readonly busy = input(false);
  readonly closeOnEscape = input(true);
  readonly closeOnBackdrop = input(false);
  /** Emits once for each actual dismissal, after the dialog is closed. */
  readonly closed = output<ModalCloseReason>();

  private readonly native = viewChild.required<ElementRef<HTMLDialogElement>>('native');
  private readonly document = inject(DOCUMENT);
  private readonly browser = isPlatformBrowser(inject(PLATFORM_ID));
  private readonly destroyRef = inject(DestroyRef);
  private readonly presentationRevision = signal(0);
  private presented: HTMLDialogElement | null = null;
  private opener: HTMLElement | null = null;
  private backdropPress = false;
  private destroyed = false;

  constructor() {
    // Synchronize model changes only after Angular has rendered the query.
    // showModal(), unlike open/show(), moves the dialog into the top layer,
    // traps focus, and makes the remainder of the document inert.
    afterRenderEffect(() => {
      const requested = this.open();
      this.presentationRevision();
      if (!this.browser || this.destroyed) return;
      const dialog = this.native().nativeElement;
      if (!requested) {
        if (this.presented) this.dismiss('external', false);
        return;
      }
      if (this.presented === dialog && dialog.open) return;
      if (!dialog.isConnected) return;
      this.opener = this.focusable(this.document.activeElement);
      this.backdropPress = false;
      dialog.showModal();
      this.presented = dialog;
    });
    this.destroyRef.onDestroy(() => {
      this.destroyed = true;
      if (this.presented) this.dismiss('external', false, false);
    });
  }

  apply(): void {
    if (!this.applyDisabled() && !this.busy()) this.dismiss('apply');
  }

  cancel(): void {
    if (!this.busy()) this.dismiss('cancel');
  }

  requestClose(): void {
    if (!this.busy()) this.dismiss('close');
  }

  onNativeCancel(event: Event): void {
    // Native Escape must never bypass application busy/dismiss policies.
    event.preventDefault();
    if (this.closeOnEscape() && !this.busy()) this.dismiss('escape');
  }

  onNativeClose(): void {
    // A delayed native close event may belong to an earlier presentation.
    // Ignore it if a newer showModal() already made the dialog open again.
    if (this.presented && !this.presented.open) this.dismiss('external');
  }

  onBackdropPress(event: PointerEvent): void {
    this.backdropPress = event.button === 0 && this.outsideDialog(event);
  }

  resetBackdropPress(): void {
    this.backdropPress = false;
  }

  onBackdropClick(event: MouseEvent): void {
    const wasOutside = this.backdropPress;
    this.resetBackdropPress();
    if (wasOutside && this.outsideDialog(event) && this.closeOnBackdrop() && !this.busy()) {
      this.dismiss('backdrop');
    }
  }

  private outsideDialog(event: MouseEvent): boolean {
    const dialog = this.presented;
    if (!dialog || event.target !== dialog) return false;
    const rect = dialog.getBoundingClientRect();
    return event.clientX < rect.left || event.clientX >= rect.right ||
      event.clientY < rect.top || event.clientY >= rect.bottom;
  }

  private dismiss(reason: ModalCloseReason, updateModel = true, emit = true): void {
    const dialog = this.presented;
    if (!dialog) return;
    // Retire this exact presentation before closing; the queued native close
    // event cannot emit the terminal reason a second time.
    this.presented = null;
    this.resetBackdropPress();
    if (dialog.open) dialog.close();
    const opener = this.opener;
    this.opener = null;
    this.restoreFocus(opener, dialog);
    if (updateModel && this.open()) {
      this.openChange.emit(false);
      // Reconcile the final owner value even when false→true is coalesced
      // during a synchronous close listener. This schedules a local render
      // effect only, not forced or application-wide change detection.
      this.presentationRevision.update((revision) => revision + 1);
    }
    if (emit && !this.destroyed) this.closed.emit(reason);
  }

  private focusable(element: Element | null): HTMLElement | null {
    return element && typeof (element as HTMLElement).focus === 'function'
      ? element as HTMLElement
      : null;
  }

  private restoreFocus(opener: HTMLElement | null, dialog: HTMLDialogElement): void {
    if (!opener?.isConnected) return;
    const active = this.document.activeElement;
    // Native dialogs normally restore the opener themselves. Never steal
    // focus from a new active modal or from an element intentionally focused
    // by the host. Explicit restoration only covers unset/retired focus.
    if (!active || active === this.document.body || dialog.contains(active)) {
      opener.focus({ preventScroll: true });
    }
  }
}
