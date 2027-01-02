import type { PositionedTopologyNode, TopologyPoint } from '../../../../../src/topology-layout.js';

interface Cubic {
  readonly start: TopologyPoint;
  readonly first: TopologyPoint;
  readonly second: TopologyPoint;
  readonly end: TopologyPoint;
}
interface Sample {
  readonly segment: number;
  readonly t: number;
  readonly distance: number;
}
export interface SignalPath {
  readonly length: number;
  pointAt(fraction: number): TopologyPoint;
}
const distance = (a: TopologyPoint, b: TopologyPoint) => Math.hypot(a.x - b.x, a.y - b.y);
const point = (q: Cubic, t: number): TopologyPoint => {
  const u = 1 - t;
  const a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
  return {
    x: a * q.start.x + b * q.first.x + c * q.second.x + d * q.end.x,
    y: a * q.start.y + b * q.first.y + c * q.second.y + d * q.end.y,
  };
};
const coordinates = (command: string): number[] => command.slice(1).trim().split(/[ ,]+/).map(Number);

/** RouteTopologyEdge emits only M/C cubic paths. A bounded arc-length table
 * places the point on the same Bezier curve without a DOM measurement or
 * reconstructing a different (e.g. orthogonal polyline) route. */
export function sampleSignalPath(path: string): SignalPath | undefined {
  if (path.length === 0 || path.length > 32768) return;
  const tokens = path.trim().match(/[MC][^MC]*/g);
  if (!tokens || tokens.length < 2 || tokens.length > 129
    || tokens.join('') !== path.trim() || tokens[0]?.[0] !== 'M') return;
  const start = coordinates(tokens[0]);
  if (start.length !== 2 || !start.every(Number.isFinite)) return;
  let origin: TopologyPoint = { x: start[0]!, y: start[1]! };
  const curves: Cubic[] = [];
  for (const token of tokens.slice(1)) {
    const n = coordinates(token);
    if (token[0] !== 'C' || n.length !== 6 || !n.every(Number.isFinite)) return;
    const end = { x: n[4]!, y: n[5]! };
    curves.push({ start: origin, first: { x: n[0]!, y: n[1]! }, second: { x: n[2]!, y: n[3]! }, end });
    origin = end;
  }
  const samples: Sample[] = [{ segment: 0, t: 0, distance: 0 }];
  let length = 0;
  let prior = curves[0]!.start;
  for (const [segment, curve] of curves.entries()) {
    // Router emits bounded paths. Chord subdivision is finer on tight
    // curved portions, but also bounded to prevent work amplification.
    const polygon = distance(curve.start, curve.first) + distance(curve.first, curve.second) + distance(curve.second, curve.end);
    const chord = distance(curve.start, curve.end);
    const count = Math.max(12, Math.min(64, Math.ceil((polygon - chord) / 2) + 12));
    for (let i = 1; i <= count; i++) {
      const t = i / count, current = point(curve, t);
      length += distance(prior, current);
      samples.push({ segment, t, distance: length });
      prior = current;
    }
  }
  if (!Number.isFinite(length) || length <= 0 || length > 1000000) return;
  return {
    length,
    pointAt(fraction: number): TopologyPoint {
      const normalized = Number.isFinite(fraction) ? Math.max(0, Math.min(1, fraction)) : 0;
      if (normalized === 0) return curves[0]!.start;
      if (normalized === 1) return curves.at(-1)!.end;
      const target = length * normalized;
      let lo = 1, hi = samples.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (samples[mid]!.distance < target) lo = mid + 1;
        else hi = mid;
      }
      const from = samples[lo - 1]!, to = samples[lo]!;
      const span = to.distance - from.distance;
      const ratio = span > 0 ? (target - from.distance) / span : 1;
      const t0 = from.segment === to.segment ? from.t : 0;
      return point(curves[to.segment]!, t0 + (to.t - t0) * ratio);
    },
  };
}

export interface SignalBubble {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** The label follows the dot but never occupies a card. If no safe position
 * exists at this instant only the label hides; the admitted journal is intact. */
export function signalBubble(
  position: TopologyPoint, length: number, width: number, height: number,
  nodes: readonly PositionedTopologyNode[],
): SignalBubble | null {
  const w = Math.max(76, Math.min(144, length * .7)), h = 30;
  if (w > width || h > height) return null;
  const clamp = (x: number, extent: number) => Math.max(0, Math.min(extent, x));
  const offsets: readonly (readonly [number, number])[] = [
    [-w / 2, -h - 7], [9, -h - 5], [9, 8], [-w - 9, -h - 5],
    [-w / 2, 8], [-w / 2, -h - 38], [-w / 2, 38], [-w / 2, -h - 70], [-w / 2, 70],
  ];
  for (const [dx, dy] of offsets) {
    const x = clamp(position.x + dx, width - w), y = clamp(position.y + dy, height - h);
    if (!nodes.some(n => x < n.x + n.width + 3 && x + w > n.x - 3
      && y < n.y + n.height + 3 && y + h > n.y - 3)) return { x, y, width: w, height: h };
  }
  return null;
}
