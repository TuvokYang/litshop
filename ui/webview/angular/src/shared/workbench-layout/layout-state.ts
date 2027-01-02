import { sidebarWidthRange } from '../../../../src/sidebar-tree.js';

export type WorkbenchMode = 'library' | 'research';
export type WorkbenchSurface = 'fluid' | 'dialogue' | 'board';
export type PanelEdge = 'left' | 'right';

export interface PanelPreference {
  readonly width: number;
  readonly collapsed: boolean;
}
export interface PanelGeometry {
  readonly width: number;
  readonly min: number;
  readonly max: number;
  readonly collapsed: boolean;
  readonly present: boolean;
}
export interface LayoutGeometry {
  readonly rail: number;
  readonly center: number;
  readonly left: PanelGeometry;
  readonly right: PanelGeometry;
  readonly columns: string;
}

export const LEFT_DEFAULT: Readonly<Record<WorkbenchMode, number>> = {
  library: 200,
  research: 228,
};
export const RIGHT_DEFAULT = 280;
export const SPLITTER_WIDTH = 5;
export const PANEL_KEY_STEP = 16;

/** Pure geometry shared by pointer, keyboard, ARIA, and the CSS grid. */
export function clampWidth(requested: number, min: number, max: number): number {
  const width = Number.isFinite(requested) ? Math.round(requested) : min;
  return Math.max(min, Math.min(max, width));
}

function pairWidths(
  left: number, right: number, minimum: number, budget: number,
): readonly [number, number] {
  if (left + right <= budget) return [left, right];
  const lmin = Math.min(left, minimum);
  const rmin = Math.min(right, minimum);
  if (budget >= lmin + rmin) {
    const extra = budget - lmin - rmin;
    const leftExtra = left - lmin;
    const rightExtra = right - rmin;
    const available = leftExtra + rightExtra;
    const l = lmin + (available > 0 ? Math.floor(extra * leftExtra / available) : 0);
    return [l, budget - l];
  }
  // Very small windows cannot hold both nominal minimums. A proportionate
  // bound still preserves all the requested centre space, with no overlap.
  const l = Math.floor(budget * left / Math.max(1, left + right));
  return [l, budget - l];
}

/**
 * Reuse legacy single-sidebar measured width bounds. When a right panel is
 * present, apply the same bounded budget to both side panels rather than
 * letting two independently clamped widths consume the central document.
 */
export function measureWorkbench(
  width: number,
  leftPreference: PanelPreference,
  rightPreference: PanelPreference,
  hasInspector: boolean,
): LayoutGeometry {
  const total = Number.isFinite(width) ? Math.max(0, Math.floor(width)) : 0;
  const narrow = total <= 700;
  const rail = Math.min(total, narrow ? 52 : 64);
  const leftDrag = Math.min(SPLITTER_WIDTH, Math.max(0, total - rail));
  const rightDrag = hasInspector
    ? Math.min(SPLITTER_WIDTH, Math.max(0, total - rail - leftDrag)) : 0;
  const content = Math.max(0, total - rail - leftDrag - rightDrag);
  const legacy = sidebarWidthRange(total);
  const centreReserve = narrow
    ? Math.max(0, content - Math.floor(total * 35 / 100))
    : Math.min(320, content);
  // Preserve single-sidebar legacy caps except where the physical columns
  // cannot fit; the three-pane version additionally reserves central width.
  const budget = Math.min(content, hasInspector ? content - centreReserve : legacy.max);
  const max = Math.min(legacy.max, budget);
  const min = Math.min(legacy.min, max);

  let left = leftPreference.collapsed ? 0 : clampWidth(leftPreference.width, min, max);
  let right = !hasInspector || rightPreference.collapsed
    ? 0 : clampWidth(rightPreference.width, min, max);
  [left, right] = pairWidths(left, right, min, budget);

  const panel = (own: number, other: number, collapsed: boolean, present: boolean): PanelGeometry => {
    const available = present ? Math.min(max, Math.max(0, budget - other)) : 0;
    return {
      width: own,
      max: available,
      // A collapsed splitter reports 0; an unusually squeezed visible panel
      // reports its actual smaller minimum instead of lying to ARIA.
      min: collapsed || !present ? 0 : Math.min(min, own, available),
      collapsed,
      present,
    };
  };
  return {
    rail,
    center: content - left - right,
    left: panel(left, right, leftPreference.collapsed, true),
    right: panel(right, left, rightPreference.collapsed, hasInspector),
    columns: `${rail}px ${left}px ${leftDrag}px minmax(0,1fr) ${rightDrag}px ${right}px`,
  };
}
