// Plain geometry for the canvas: sizes, grid snapping, ports and rectangles. World units are CSS pixels at zoom 1.
export interface Pt {
  x: number;
  y: number;
}
export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const GRID = 20;
export const NODE_W = 220;
export const NODE_H = 100;
export const PORT_R = 6;
/** Hit slop around a port so a pointer lands on it without precision. */
export const PORT_HIT = 12;

export const snap = (v: number, grid = GRID): number => Math.round(v / grid) * grid;
export const snapPt = (p: Pt, grid = GRID): Pt => ({ x: snap(p.x, grid), y: snap(p.y, grid) });

export const rectOf = (p: Pt): Rect => ({ x: p.x, y: p.y, w: NODE_W, h: NODE_H });
export const center = (r: Rect): Pt => ({ x: r.x + r.w / 2, y: r.y + r.h / 2 });
export const inPort = (r: Rect): Pt => ({ x: r.x, y: r.y + r.h / 2 });
export const outPort = (r: Rect): Pt => ({ x: r.x + r.w, y: r.y + r.h / 2 });

export const contains = (r: Rect, p: Pt): boolean => p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h;
export const intersects = (a: Rect, b: Rect): boolean => a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
export const inflate = (r: Rect, d: number): Rect => ({ x: r.x - d, y: r.y - d, w: r.w + 2 * d, h: r.h + 2 * d });

export function union(rs: Rect[]): Rect | null {
  if (!rs.length) return null;
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const r of rs) {
    x0 = Math.min(x0, r.x);
    y0 = Math.min(y0, r.y);
    x1 = Math.max(x1, r.x + r.w);
    y1 = Math.max(y1, r.y + r.h);
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** A rectangle from two corners in any order (marquee). */
export const rectFrom = (a: Pt, b: Pt): Rect => ({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) });

export const dist = (a: Pt, b: Pt): number => Math.hypot(a.x - b.x, a.y - b.y);

/** Distance from a point to the segment a-b. */
export function distToSegment(p: Pt, a: Pt, b: Pt): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len2 = dx * dx + dy * dy;
  if (len2 === 0) return dist(p, a);
  const t = Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2));
  return dist(p, { x: a.x + t * dx, y: a.y + t * dy });
}

export const distToPolyline = (p: Pt, pts: Pt[]): number => {
  let best = Infinity;
  for (let i = 1; i < pts.length; i++) best = Math.min(best, distToSegment(p, pts[i - 1], pts[i]));
  return best;
};
