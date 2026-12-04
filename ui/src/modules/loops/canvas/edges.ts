// Edge routing. Forward edges are cubic curves from the right port of the source to the left port of the target; a return
// edge leaves the bottom of its source, runs under both boxes on its own lane and comes back up into the bottom of its
// target, so it never crosses the forward flow. Every route also gives a polyline for hit-testing and a label anchor.
import type { Edge, LoopDef } from "../../../bindings/loops";
import { dist, inPort, outPort, type Pt, type Rect } from "./geometry";

export interface EdgeGeom {
  id: string;
  d: string;
  /** Polyline following the path closely enough for hit-testing. */
  points: Pt[];
  /** Where the label sits (centred). */
  label: Pt;
  from: Pt;
  to: Pt;
}

const R = 10;

function bezier(a: Pt, c1: Pt, c2: Pt, b: Pt, t: number): Pt {
  const u = 1 - t;
  return {
    x: u * u * u * a.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t * t * t * b.x,
    y: u * u * u * a.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t * t * t * b.y,
  };
}

export function forwardGeom(id: string, a: Rect, b: Rect): EdgeGeom {
  const s = outPort(a);
  const t = inPort(b);
  const dx = Math.max(48, Math.abs(t.x - s.x) / 2);
  const c1 = { x: s.x + dx, y: s.y };
  const c2 = { x: t.x - dx, y: t.y };
  const points: Pt[] = [];
  for (let i = 0; i <= 16; i++) points.push(bezier(s, c1, c2, t, i / 16));
  return { id, d: `M${s.x} ${s.y}C${c1.x} ${c1.y} ${c2.x} ${c2.y} ${t.x} ${t.y}`, points, label: bezier(s, c1, c2, t, 0.5), from: s, to: t };
}

export function returnGeom(id: string, a: Rect, b: Rect, lane: number): EdgeGeom {
  let sx = a.x + a.w / 2;
  let tx = b.x + b.w / 2;
  if (Math.abs(sx - tx) < 3 * R) {
    // Same column or the same box: spread the two ends so the loop is visible.
    sx += 3 * R;
    tx -= 3 * R;
  }
  const sy = a.y + a.h;
  const ty = b.y + b.h;
  const yy = Math.max(sy, ty) + 28 + lane * 22;
  const dir = tx > sx ? 1 : -1;
  const d = `M${sx} ${sy}V${yy - R}Q${sx} ${yy} ${sx + dir * R} ${yy}H${tx - dir * R}Q${tx} ${yy} ${tx} ${yy - R}V${ty}`;
  const points: Pt[] = [{ x: sx, y: sy }, { x: sx, y: yy }, { x: tx, y: yy }, { x: tx, y: ty }];
  return { id, d, points, label: { x: (sx + tx) / 2, y: yy }, from: { x: sx, y: sy }, to: { x: tx, y: ty } };
}

/** Lane of each return edge: the shorter the span, the closer to the boxes, so nested returns do not cross. */
export function returnLanes(def: LoopDef, pos: ReadonlyMap<string, Pt>): Map<string, number> {
  const returns = def.edges.filter((e) => e.kind === "return");
  const span = (e: Edge) => Math.abs((pos.get(e.from)?.x ?? 0) - (pos.get(e.to)?.x ?? 0));
  const sorted = [...returns].sort((x, y) => span(x) - span(y) || (x.id < y.id ? -1 : 1));
  return new Map(sorted.map((e, i) => [e.id, i]));
}

export const polylineLength = (pts: Pt[]): number => pts.slice(1).reduce((s, p, i) => s + dist(p, pts[i]), 0);
