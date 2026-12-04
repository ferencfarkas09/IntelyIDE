// The minimap model. It is virtualised: boxes are drawn on a coarse grid of `cell` pixels, one rectangle per occupied cell,
// so 200 steps (or 20 000) never produce more rectangles than the minimap has cells. Pure; the component only draws it.
import { NODE_H, NODE_W, union, type Pt, type Rect } from "./geometry";
import { visibleWorld, type Size, type View } from "./viewport";

export interface MiniRect {
  x: number;
  y: number;
  w: number;
  h: number;
  /** Highest-priority state among the steps in the cell. */
  tone: "plain" | "selected" | "error" | "warning";
}
export interface MiniModel {
  rects: MiniRect[];
  /** The visible part of the canvas, in minimap pixels. */
  viewport: Rect;
  scale: number;
  origin: Pt;
}

const rank = { plain: 0, selected: 1, warning: 2, error: 3 } as const;

export function miniModel(pos: ReadonlyMap<string, Pt>, size: Size, view: View, canvas: Size, tone: (id: string) => MiniRect["tone"], cell = 3, pad = 40): MiniModel {
  const boxes: Rect[] = [...pos.values()].map((p) => ({ x: p.x, y: p.y, w: NODE_W, h: NODE_H }));
  const vis = visibleWorld(view, canvas);
  const world = union([...boxes, vis]) ?? { x: 0, y: 0, w: 1, h: 1 };
  const w = { x: world.x - pad, y: world.y - pad, w: world.w + 2 * pad, h: world.h + 2 * pad };
  const scale = Math.min(size.w / w.w, size.h / w.h);
  const ox = (size.w - w.w * scale) / 2 - w.x * scale;
  const oy = (size.h - w.h * scale) / 2 - w.y * scale;
  const cells = new Map<number, MiniRect>();
  const cols = Math.ceil(size.w / cell) + 2;
  for (const [id, p] of pos) {
    const x = Math.round((p.x * scale + ox) / cell) * cell;
    const y = Math.round((p.y * scale + oy) / cell) * cell;
    const key = Math.round(y / cell) * cols + Math.round(x / cell);
    const t = tone(id);
    const prev = cells.get(key);
    if (!prev) cells.set(key, { x, y, w: Math.max(cell, NODE_W * scale), h: Math.max(cell, NODE_H * scale), tone: t });
    else if (rank[t] > rank[prev.tone]) prev.tone = t;
  }
  return {
    rects: [...cells.values()],
    viewport: { x: vis.x * scale + ox, y: vis.y * scale + oy, w: vis.w * scale, h: vis.h * scale },
    scale,
    origin: { x: ox, y: oy },
  };
}

/** The world point under a minimap pixel. */
export const miniToWorld = (m: MiniModel, p: Pt): Pt => ({ x: (p.x - m.origin.x) / m.scale, y: (p.y - m.origin.y) / m.scale });
