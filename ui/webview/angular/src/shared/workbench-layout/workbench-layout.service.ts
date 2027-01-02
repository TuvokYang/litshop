import { DestroyRef, Injectable, computed, inject, signal } from '@angular/core';
import {
  LEFT_DEFAULT, RIGHT_DEFAULT, PANEL_KEY_STEP, clampWidth, measureWorkbench,
  type PanelPreference, type PanelEdge, type WorkbenchMode,
} from './layout-state';

interface Drag {
  readonly edge: PanelEdge;
  readonly pointer: number;
  readonly startX: number;
  readonly startWidth: number;
  readonly target: HTMLElement;
}
interface Preferences {
  readonly left: PanelPreference;
  readonly right: PanelPreference;
}
const defaults = (mode: WorkbenchMode): Preferences => ({
  left: { width: LEFT_DEFAULT[mode], collapsed: false },
  right: { width: RIGHT_DEFAULT, collapsed: false },
});

/** Scope to a single layout instance; no project or business state here. */
@Injectable()
export class WorkbenchLayoutService {
  private readonly destroyRef = inject(DestroyRef);
  private readonly available = signal(1280);
  private readonly mode = signal<WorkbenchMode>('library');
  private readonly inspector = signal(false);
  private readonly preferences = signal<Readonly<Record<WorkbenchMode, Preferences>>>({
    library: defaults('library'), research: defaults('research'),
  });
  private drag: Drag | null = null;
  private stopObserving: (() => void) | null = null;
  readonly geometry = computed(() => {
    const preference = this.preferences()[this.mode()];
    return measureWorkbench(this.available(), preference.left, preference.right, this.inspector());
  });

  constructor() {
    this.destroyRef.onDestroy(() => {
      this.retireDrag();
      this.stopObserving?.();
    });
  }

  configure(mode: WorkbenchMode, hasInspector: boolean): void {
    if (this.mode() !== mode || this.inspector() !== hasInspector) this.retireDrag();
    this.mode.set(mode);
    this.inspector.set(hasInspector);
  }

  /** Resize clamps the displayed columns but never rewrites the preference. */
  measure(width: number): void {
    this.available.set(width);
  }

  observe(body: HTMLElement): void {
    this.stopObserving?.();
    const measure = () => this.measure(body.getBoundingClientRect().width);
    measure();
    const window = body.ownerDocument.defaultView;
    if (typeof ResizeObserver === 'function') {
      const observer = new ResizeObserver(measure);
      observer.observe(body);
      this.stopObserving = () => observer.disconnect();
    } else if (window) {
      window.addEventListener('resize', measure, { passive: true });
      this.stopObserving = () => window.removeEventListener('resize', measure);
    }
  }

  toggle(edge: PanelEdge): void {
    if (!this.geometry()[edge].present) return;
    this.retireDrag();
    this.change(edge, previous => ({ ...previous, collapsed: !previous.collapsed }));
  }

  resize(edge: PanelEdge, requested: number): void {
    const current = this.geometry()[edge];
    if (!current.present) return;
    if (current.collapsed) this.change(edge, previous => ({ ...previous, collapsed: false }));
    const range = this.geometry()[edge];
    this.change(edge, previous => ({
      ...previous,
      width: clampWidth(requested, range.min, range.max),
    }));
  }

  keydown(edge: PanelEdge, event: KeyboardEvent): void {
    if (!this.geometry()[edge].present) return;
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      this.toggle(edge);
      return;
    }
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    this.retireDrag();
    if (this.geometry()[edge].collapsed) {
      this.change(edge, previous => ({ ...previous, collapsed: false }));
    }
    const panel = this.geometry()[edge];
    const step = (event.key === 'ArrowRight' ? 1 : -1)
      * (edge === 'left' ? 1 : -1) * PANEL_KEY_STEP;
    this.resize(edge, event.key === 'Home' ? panel.min : event.key === 'End' ? panel.max : panel.width + step);
  }

  pointerDown(edge: PanelEdge, event: PointerEvent): void {
    if (event.button !== 0 || event.isPrimary === false || this.drag
      || !this.geometry()[edge].present || !Number.isFinite(event.clientX)) return;
    const target = event.currentTarget as HTMLElement | null;
    if (!target || typeof target.setPointerCapture !== 'function') return;
    try {
      target.setPointerCapture(event.pointerId);
    } catch {
      return;
    }
    if (this.geometry()[edge].collapsed) {
      this.change(edge, previous => ({ ...previous, collapsed: false }));
    }
    const startWidth = this.geometry()[edge].width;
    target.focus({ preventScroll: true });
    this.drag = { edge, pointer: event.pointerId, startX: event.clientX, startWidth, target };
    event.preventDefault();
  }

  pointerMove(edge: PanelEdge, event: PointerEvent): void {
    const drag = this.drag;
    if (!drag || drag.edge !== edge || event.pointerId !== drag.pointer
      || event.currentTarget !== drag.target || !Number.isFinite(event.clientX)) return;
    const delta = (event.clientX - drag.startX) * (edge === 'left' ? 1 : -1);
    this.resize(edge, drag.startWidth + delta);
  }

  pointerEnd(edge: PanelEdge, event: PointerEvent): void {
    if (this.drag?.edge === edge && this.drag.pointer === event.pointerId) this.retireDrag();
  }

  private retireDrag(): void {
    const drag = this.drag;
    this.drag = null;
    if (drag && drag.target.hasPointerCapture?.(drag.pointer)) {
      try { drag.target.releasePointerCapture(drag.pointer); } catch { /* capture already gone */ }
    }
  }

  private change(edge: PanelEdge, edit: (previous: PanelPreference) => PanelPreference): void {
    const mode = this.mode();
    this.preferences.update(all => ({
      ...all,
      [mode]: { ...all[mode], [edge]: edit(all[mode][edge]) },
    }));
  }
}
