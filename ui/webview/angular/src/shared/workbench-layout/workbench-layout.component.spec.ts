import { Component, signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { measureWorkbench } from './layout-state';
import { WorkbenchLayoutComponent } from './workbench-layout.component';
import { WorkbenchLayoutService } from './workbench-layout.service';
import type { WorkbenchMode, WorkbenchSurface } from './layout-state';

describe('workbench geometry', () => {
  const left = { width: 228, collapsed: false };
  const right = { width: 280, collapsed: false };

  it('preserves legacy sidebar width bounds and responsive rail', () => {
    const wide = measureWorkbench(1500, left, right, false);
    expect([wide.rail, wide.left.width, wide.right.width]).toEqual([64, 228, 0]);
    const narrow = measureWorkbench(180, left, right, false);
    expect([narrow.rail, narrow.left.width, narrow.left.min, narrow.left.max]).toEqual([52, 63, 63, 63]);
    expect(narrow.center).toBe(60);
  });

  it('keeps both panels within one central area budget across conflicting requests', () => {
    for (const width of [0, 64, 180, 320, 700, 701, 900, 1200, 1800]) {
      const geometry = measureWorkbench(width, { width: 420, collapsed: false }, { width: 420, collapsed: false }, true);
      expect(geometry.center).toBeGreaterThanOrEqual(0);
      expect(geometry.rail + geometry.left.width + geometry.center + geometry.right.width).toBeLessThanOrEqual(width);
      if (width > 700) expect(geometry.center).toBeGreaterThanOrEqual(320);
      if (width <= 700) expect(geometry.left.width + geometry.right.width).toBeLessThanOrEqual(Math.floor(width * 35 / 100));
      for (const pane of [geometry.left, geometry.right]) {
        expect(pane.width).toBeGreaterThanOrEqual(pane.min);
        expect(pane.width).toBeLessThanOrEqual(pane.max);
      }
    }
  });

  it('collapses either side without swallowing the other panel or main document', () => {
    const geometry = measureWorkbench(1100, { ...left, collapsed: true }, right, true);
    expect([geometry.left.width, geometry.left.min, geometry.right.width]).toEqual([0, 0, 280]);
    const both = measureWorkbench(1100, { ...left, collapsed: true }, { ...right, collapsed: true }, true);
    expect([both.left.width, both.right.width, both.center]).toEqual([0, 0, 1026]);
  });
});

@Component({
  standalone: true,
  imports: [WorkbenchLayoutComponent],
  template: `
    <lit-workbench-layout
      layoutId="fixture"
      [mode]="mode()"
      [surface]="surface()"
      [hasInspector]="hasInspector()"
    >
      <span workbench-header id="header">Header</span>
      <button workbench-rail id="rail">Rail</button>
      <input workbench-sidebar id="sidebar" />
      <input workbench-main id="main" />
      <input workbench-inspector id="inspector" />
      <span workbench-status id="status">Status</span>
    </lit-workbench-layout>
  `,
})
class Host {
  readonly mode = signal<WorkbenchMode>('library');
  readonly hasInspector = signal(true);
  readonly surface = signal<WorkbenchSurface>('fluid');
}

describe('WorkbenchLayoutComponent', () => {
  let fixture: ComponentFixture<Host>;
  let service: WorkbenchLayoutService;
  let root: HTMLElement;

  async function settle(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
    fixture.detectChanges();
  }

  beforeEach(async () => {
    await TestBed.configureTestingModule({ imports: [Host] }).compileComponents();
    fixture = TestBed.createComponent(Host);
    fixture.detectChanges();
    const layout = fixture.debugElement.query(By.directive(WorkbenchLayoutComponent));
    service = layout.injector.get(WorkbenchLayoutService);
    root = layout.nativeElement;
    // jsdom has no actual CSS layout; set the observed body width via the
    // same scoped service entry point that a real ResizeObserver uses.
    await settle();
    service.measure(1500);
    await settle();
  });

  afterEach(() => {
    fixture.destroy();
    vi.restoreAllMocks();
  });

  function separator(edge: 'left' | 'right'): HTMLElement {
    return root.querySelector<HTMLElement>(`[data-edge="${edge}"] [role="separator"]`)!;
  }

  function fold(edge: 'left' | 'right'): HTMLButtonElement {
    return root.querySelector<HTMLButtonElement>(`[data-edge="${edge}"] button`)!;
  }

  function panel(id: 'fixture-left' | 'fixture-right'): HTMLElement {
    return root.querySelector<HTMLElement>(`#${id}`)!;
  }

  function key(edge: 'left' | 'right', keyName: string): void {
    separator(edge).dispatchEvent(new KeyboardEvent('keydown', { key: keyName, bubbles: true, cancelable: true }));
  }

  it('projects shell/status/main/sidebars into stable native slots', async () => {
    expect(root.querySelector('.browser-header #header')).not.toBeNull();
    expect(root.querySelector('.browser-nav #rail')).not.toBeNull();
    expect(root.querySelector('.browser-surface #main')).not.toBeNull();
    expect(root.querySelector('.browser-global-status #status')).not.toBeNull();
    const main = root.querySelector<HTMLInputElement>('#main')!;
    main.value = 'unsaved';
    main.focus();
    const right = root.querySelector('#inspector');
    fold('right').click();
    await settle();
    expect(panel('fixture-right').hidden).toBe(true);
    expect(root.querySelector('#inspector')).toBe(right);
    expect(root.querySelector<HTMLInputElement>('#main')!.value).toBe('unsaved');
    fold('right').click();
    fixture.componentInstance.surface.set('board');
    await settle();
    expect(panel('fixture-right').hidden).toBe(false);
    expect(root.querySelector('.workbench-primary')?.getAttribute('data-surface')).toBe('board');
    expect(root.querySelector('#main')).toBe(main);
    fixture.componentInstance.surface.set('dialogue');
    await settle();
    expect(root.querySelector('.workbench-primary')?.getAttribute('data-surface')).toBe('dialogue');
  });

  it('keeps one actual width range for keyboard, fold, and ARIA; restores mode-specific preferences', async () => {
    expect(separator('left').getAttribute('aria-valuenow')).toBe('200');
    expect(separator('left').getAttribute('aria-controls')).toBe('fixture-left');
    expect(separator('right').getAttribute('aria-orientation')).toBe('vertical');
    key('left', 'ArrowRight');
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('216');
    key('right', 'ArrowLeft');
    await settle();
    expect(separator('right').getAttribute('aria-valuenow')).toBe('296');
    key('left', 'Enter');
    await settle();
    expect(panel('fixture-left').hidden).toBe(true);
    expect(fold('left').getAttribute('aria-expanded')).toBe('false');
    expect(separator('left').getAttribute('aria-valuenow')).toBe('0');
    fold('left').click();
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('216');
    fixture.componentInstance.mode.set('research');
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('228');
    fixture.componentInstance.mode.set('library');
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('216');
    service.measure(180);
    await settle();
    expect(Number(separator('left').getAttribute('aria-valuenow'))).toBeLessThan(216);
    service.measure(1500);
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('216');
  });

  it('uses actual pointer capture with stable origin; ignores wrong pointer and cancelled drag', async () => {
    const left = separator('left');
    const right = separator('right');
    const capture = vi.fn();
    const release = vi.fn();
    Object.defineProperties(left, {
      setPointerCapture: { value: capture, configurable: true },
      releasePointerCapture: { value: release, configurable: true },
      hasPointerCapture: { value: () => true, configurable: true },
    });
    function pointer(target: HTMLElement, name: string, x: number, id: number): void {
      const event = new MouseEvent(name, { button: 0, clientX: x, bubbles: true, cancelable: true });
      Object.defineProperty(event, 'pointerId', { value: id });
      Object.defineProperty(event, 'isPrimary', { value: true });
      target.dispatchEvent(event);
    }
    pointer(left, 'pointerdown', 200, 8);
    expect(capture).toHaveBeenCalledWith(8);
    pointer(left, 'pointermove', 230, 9);
    pointer(right, 'pointermove', 230, 8);
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('200');
    pointer(left, 'pointermove', 250, 8);
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('250');
    pointer(left, 'pointercancel', 250, 8);
    expect(release).toHaveBeenCalledWith(8);
    pointer(left, 'pointermove', 300, 8);
    await settle();
    expect(separator('left').getAttribute('aria-valuenow')).toBe('250');
    fixture.componentInstance.hasInspector.set(false);
    await settle();
    expect(panel('fixture-right').hidden).toBe(true);
    expect(root.querySelector<HTMLElement>('.workbench-split-right')!.hidden).toBe(true);
  });
});
