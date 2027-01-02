import { Component, signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ModalComponent, type ModalCloseReason, type ModalSize } from './index';

@Component({
  standalone: true,
  imports: [ModalComponent],
  template: `
    <button id="opener" (click)="shown.set(true)">Open</button>
    <lit-modal
      [(open)]="shown"
      title="研究设置"
      [busy]="busy()"
      [applyDisabled]="invalid()"
      [closeOnEscape]="escape()"
      [closeOnBackdrop]="backdrop()"
      [centerX]="center()"
      [centerY]="centerY()"
      [size]="size()"
      [showFooter]="footer()"
      describedBy="document-help"
      (closed)="results.push($event)"
    >
      <p id="document-help">Fixture body</p>
      <input id="body-input" />
      <button type="button" modal-actions id="custom">Custom</button>
    </lit-modal>
  `,
})
class Host {
  readonly shown = signal(false);
  readonly busy = signal(false);
  readonly invalid = signal(false);
  readonly escape = signal(true);
  readonly backdrop = signal(false);
  readonly center = signal<number | null>(null);
  readonly footer = signal(true);
  readonly centerY = signal<number | null>(null);
  readonly size = signal<ModalSize>('regular');
  readonly results: ModalCloseReason[] = [];
}

describe('ModalComponent native dialog lifecycle', () => {
  let fixture: ComponentFixture<Host>;
  let host: Host;
  let opener: HTMLButtonElement;
  let dialog: HTMLDialogElement;
  let showModal: ReturnType<typeof vi.spyOn>;
  let nativeClose: ReturnType<typeof vi.spyOn>;

  async function settle(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
    fixture.detectChanges();
  }

  async function reveal(): Promise<void> {
    opener.focus();
    opener.click();
    await settle();
    expect(dialog.open).toBe(true);
  }

  async function reopen(): Promise<void> {
    // Separate physical user interactions still verify the settled hidden
    // state and real native show before attempting another dismissal.
    await settle();
    expect(host.shown()).toBe(false);
    expect(dialog.open).toBe(false);
    opener.click();
    await settle();
    expect(host.shown()).toBe(true);
    expect(dialog.open).toBe(true);
  }

  function button(selector: string): HTMLButtonElement {
    return dialog.querySelector<HTMLButtonElement>(selector)!;
  }

  function escape(): Event {
    const event = new Event('cancel', { cancelable: true });
    dialog.dispatchEvent(event);
    return event;
  }

  function outsidePointerPress(): void {
    dialog.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, clientX: 0, clientY: 0 }));
  }

  function clickPosition(x: number, y: number): void {
    dialog.dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: x, clientY: y }));
  }

  beforeEach(async () => {
    await TestBed.configureTestingModule({ imports: [Host] }).compileComponents();
    fixture = TestBed.createComponent(Host);
    host = fixture.componentInstance;
    fixture.detectChanges();
    opener = fixture.nativeElement.querySelector('#opener');
    dialog = fixture.nativeElement.querySelector('dialog');
    // The unit environment supplies only the platform boundary. Native
    // behaviour (inertness/tab trap) requires a browser test, not a jsdom mock.
    // Define instance methods because some DOM test runners omit showModal().
    Object.defineProperty(dialog, 'showModal', { configurable: true, value: () => {
      dialog.open = true;
      dialog.querySelector<HTMLInputElement>('#body-input')!.focus();
    }});
    Object.defineProperty(dialog, 'close', { configurable: true, value: () => {
      dialog.open = false;
      // Real close dispatch is queued; tests explicitly deliver it below to
      // exercise stale close events after reopen rather than hiding a race.
    }});
    showModal = vi.spyOn(dialog, 'showModal');
    nativeClose = vi.spyOn(dialog, 'close');
    vi.spyOn(dialog, 'getBoundingClientRect').mockReturnValue({
      x: 20, y: 20, left: 20, top: 20, right: 300, bottom: 240,
      width: 280, height: 220, toJSON: () => ({}),
    } as DOMRect);
  });

  afterEach(() => {
    fixture.destroy();
    vi.restoreAllMocks();
  });

  it('applies only the explicit statistics size and optional vertical anchor', async () => {
    expect(dialog.classList.contains('api-statistics')).toBe(false);
    expect(dialog.style.getPropertyValue('--lit-modal-center-y')).toBe('');
    host.size.set('statistics');
    host.centerY.set(425);
    await reveal();
    expect(dialog.getAttribute('data-size')).toBe('statistics');
    expect(dialog.classList.contains('api-statistics')).toBe(true);
    expect(dialog.style.getPropertyValue('--lit-modal-center-y')).toBe('425px');
  });

  it('projects content, exposes accessible title, and uses one native showModal per opening', async () => {
    expect(dialog.open).toBe(false);
    expect(showModal).not.toHaveBeenCalled();
    await reveal();
    expect(showModal).toHaveBeenCalledTimes(1);
    expect(dialog.getAttribute('aria-label')).toBe('研究设置');
    expect(dialog.getAttribute('aria-describedby')).toBe('document-help');
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    expect(dialog.querySelector('.lit-modal-body #document-help')).not.toBeNull();
    expect(dialog.querySelector('.lit-modal-footer #custom')).not.toBeNull();
    host.center.set(440);
    await settle();
    expect(dialog.style.getPropertyValue('--lit-modal-center-x')).toBe('440px');
    expect(showModal).toHaveBeenCalledTimes(1);
    host.footer.set(false);
    await settle();
    expect(dialog.querySelector('footer')?.hidden).toBe(true);
    expect(host.shown()).toBe(true);
  });

  it('two-way binds Apply/Cancel/Close, emits one reason per close, and restores focus', async () => {
    await reveal();
    button('.lit-modal-apply').click();
    expect(host.shown()).toBe(false);
    expect(dialog.open).toBe(false);
    expect(host.results).toEqual(['apply']);
    expect(fixture.nativeElement.ownerDocument.activeElement).toBe(opener);
    dialog.dispatchEvent(new Event('close'));
    expect(host.results).toEqual(['apply']);
    await reopen();
    button('.lit-modal-footer .lit-modal-action:not(.lit-modal-apply)').click();
    expect(host.shown()).toBe(false);
    expect(host.results).toEqual(['apply', 'cancel']);
    await reopen();
    button('.lit-modal-close').click();
    expect(host.shown()).toBe(false);
    expect(host.results).toEqual(['apply', 'cancel', 'close']);
    expect(nativeClose).toHaveBeenCalledTimes(3);
  });

  it('reconciles a coalesced same-render-turn owner reopen without duplicate dismissal', async () => {
    await reveal();
    button('.lit-modal-apply').click();
    expect(host.shown()).toBe(false);
    expect(dialog.open).toBe(false);
    expect(host.results).toEqual(['apply']);
    // The owner intentionally reopens before Angular has rendered false.
    host.shown.set(true);
    await settle();
    expect(host.shown()).toBe(true);
    expect(dialog.open).toBe(true);
    expect(showModal).toHaveBeenCalledTimes(2);
    dialog.dispatchEvent(new Event('close'));
    expect(host.results).toEqual(['apply']);
    button('.lit-modal-footer .lit-modal-action:not(.lit-modal-apply)').click();
    await settle();
    expect(host.shown()).toBe(false);
    expect(dialog.open).toBe(false);
    expect(host.results).toEqual(['apply', 'cancel']);
    expect(nativeClose).toHaveBeenCalledTimes(2);
  });

  it('prevents disabled apply, busy close, and disallowed Escape or backdrop', async () => {
    await reveal();
    host.invalid.set(true);
    await settle();
    expect(button('.lit-modal-apply').disabled).toBe(true);
    button('.lit-modal-apply').click();
    expect(host.shown()).toBe(true);
    outsidePointerPress();
    clickPosition(0, 0);
    expect(host.shown()).toBe(true);
    host.escape.set(false);
    await settle();
    expect(escape().defaultPrevented).toBe(true);
    expect(host.shown()).toBe(true);
    host.escape.set(true);
    host.busy.set(true);
    host.backdrop.set(true);
    await settle();
    expect(button('.lit-modal-close').disabled).toBe(true);
    expect(escape().defaultPrevented).toBe(true);
    outsidePointerPress();
    clickPosition(0, 0);
    expect(host.results).toEqual([]);
    expect(host.shown()).toBe(true);
    host.busy.set(false);
    await settle();
    expect(escape().defaultPrevented).toBe(true);
    expect(host.shown()).toBe(false);
    expect(host.results).toEqual(['escape']);
  });

  it('backdrop policy requires press and click outside, and never treats dialog padding as backdrop', async () => {
    await reveal();
    host.backdrop.set(true);
    await settle();
    clickPosition(0, 0); // no preceding pointer press
    expect(host.shown()).toBe(true);
    outsidePointerPress();
    clickPosition(21, 22); // released into the dialog
    expect(host.shown()).toBe(true);
    dialog.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, clientX: 21, clientY: 22 }));
    clickPosition(0, 0); // dragged from surface to backdrop
    expect(host.shown()).toBe(true);
    outsidePointerPress();
    clickPosition(0, 0);
    expect(host.shown()).toBe(false);
    expect(host.results).toEqual(['backdrop']);
  });

  it('closes on parent model change and ignores a stale native close after reopen', async () => {
    await reveal();
    host.shown.set(false);
    await settle();
    expect(dialog.open).toBe(false);
    expect(host.results).toEqual(['external']);
    await reopen();
    dialog.dispatchEvent(new Event('close'));
    expect(dialog.open).toBe(true);
    expect(host.shown()).toBe(true);
    expect(host.results).toEqual(['external']);
    dialog.close(); // e.g. externally submitted method=dialog form
    dialog.dispatchEvent(new Event('close'));
    expect(host.shown()).toBe(false);
    expect(host.results).toEqual(['external', 'external']);
  });
});
