// Hit-testing in world coordinates. `order` is the draw order (last = on top), so the topmost box wins.
import { PORT_HIT, contains, distToPolyline, inflate, intersects, inPort, outPort, rectOf, rectFrom, type Pt, type Rect } from "./geometry";
import type { EdgeGeom } from "./edges";

export type PortSide = "in" | "out";
export interface PortHit {
  id: string;
  side: PortSide;
}

export function hitNode(pos: ReadonlyMap<string, Pt>, p: Pt, order: readonly string[]): string | null {
  for (let i = order.length - 1; i >= 0; i--) {
    const at = pos.get(order[i]);
    if (at && contains(rectOf(at), p)) return order[i];
  }
  return null;
}

/** A port is hit within PORT_HIT of its centre (a little outside the box counts, so ports are easy to grab). */
export function hitPort(pos: ReadonlyMap<string, Pt>, p: Pt, order: readonly string[], sides: readonly PortSide[] = ["in", "out"]): PortHit | null {
  const r2 = PORT_HIT * PORT_HIT;
  for (let i = order.length - 1; i >= 0; i--) {
    const at = pos.get(order[i]);
    if (!at) continue;
    const r = rectOf(at);
    for (const side of sides) {
      const c = side === "in" ? inPort(r) : outPort(r);
      if ((p.x - c.x) ** 2 + (p.y - c.y) ** 2 <= r2) return { id: order[i], side };
    }
  }
  return null;
}

export function hitEdge(geoms: Iterable<EdgeGeom>, p: Pt, tol = 6): string | null {
  let best: string | null = null;
  let bestD = tol;
  for (const g of geoms) {
    const d = distToPolyline(p, g.points);
    if (d <= bestD) {
      bestD = d;
      best = g.id;
    }
  }
  return best;
}

/** Nodes touched by (or, with `contain`, fully inside) the marquee. */
export function nodesInRect(pos: ReadonlyMap<string, Pt>, area: Rect, contain = false): string[] {
  const out: string[] = [];
  for (const [id, at] of pos) {
    const r = rectOf(at);
    const ok = contain ? r.x >= area.x && r.y >= area.y && r.x + r.w <= area.x + area.w && r.y + r.h <= area.y + area.h : intersects(r, area);
    if (ok) out.push(id);
  }
  return out;
}

export const marquee = (a: Pt, b: Pt): Rect => rectFrom(a, b);
export { inflate };
