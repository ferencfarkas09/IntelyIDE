// Deterministic layered layout. Columns are the derived stages (so a node sits in the column the run view uses), rows are
// ordered by a few barycentre sweeps to cut crossings, every column is centred on the tallest one and the result is
// snapped to the grid. Positions the person placed (node.layout with both x and y) are never moved: `autoLayout` takes
// them as obstacles and puts the other nodes around them. No randomness, no timing: the same loop gives the same boxes.
import type { LoopDef, Node } from "../../../bindings/loops";
import { GRID, NODE_H, NODE_W, intersects, inflate, snap, type Pt, type Rect } from "./geometry";
import { indexOf, layers } from "./model";

export const GAP_X = 80;
export const GAP_Y = 40;
const PITCH_X = NODE_W + GAP_X;
const PITCH_Y = NODE_H + GAP_Y;

/** The position the designer stored, or `null` when the node was never placed (or only half: both coordinates are needed). */
export function manualPos(n: Node): Pt | null {
  const l = n.layout;
  return l && typeof l.x === "number" && typeof l.y === "number" ? { x: l.x, y: l.y } : null;
}

export function manualPositions(def: LoopDef): Map<string, Pt> {
  const m = new Map<string, Pt>();
  for (const n of def.nodes) {
    const p = manualPos(n);
    if (p) m.set(n.id, p);
  }
  return m;
}

/** Position of every node for drawing: the stored one, else the automatic one. */
export function resolvePositions(def: LoopDef): Map<string, Pt> {
  return autoLayout(def, manualPositions(def));
}

/** Lays out every node of `def` that is not in `pinned`; pinned nodes keep their place and are avoided. Returns all positions. */
export function autoLayout(def: LoopDef, pinned: ReadonlyMap<string, Pt> = new Map()): Map<string, Pt> {
  const result = new Map<string, Pt>(pinned);
  const free = def.nodes.filter((n) => !pinned.has(n.id));
  if (free.length === 0) return result;

  const ix = indexOf(def);
  const layer = layers(ix);
  const cols: string[][] = [];
  for (const n of def.nodes) {
    const l = layer.get(n.id) ?? 0;
    (cols[l] ??= []).push(n.id);
  }
  for (let i = 0; i < cols.length; i++) cols[i] ??= [];
  const widest = Math.max(1, ...cols.map((c) => c.length));
  const slot = new Map<string, number>(); // vertical slot of every node, in units of PITCH_Y
  const place = () => {
    for (const c of cols) c.forEach((id, i) => slot.set(id, i + (widest - c.length) / 2));
  };
  place();

  const bary = (id: string, dir: "in" | "out"): number | null => {
    const ns = (dir === "in" ? ix.inn : ix.out).get(id)!;
    if (!ns.length) return null;
    let s = 0;
    for (const n of ns) s += slot.get(n)!;
    return s / ns.length;
  };
  const sweep = (order: number[], dir: "in" | "out") => {
    for (const i of order) {
      const c = cols[i];
      const keyed = c.map((id, idx) => ({ id, idx, b: bary(id, dir) ?? slot.get(id)! }));
      keyed.sort((a, b) => a.b - b.b || a.idx - b.idx);
      cols[i] = keyed.map((k) => k.id);
      cols[i].forEach((id, j) => slot.set(id, j + (widest - cols[i].length) / 2));
    }
  };
  const down = cols.map((_, i) => i);
  const up = [...down].reverse();
  for (let r = 0; r < 4; r++) {
    sweep(down.slice(1), "in");
    sweep(up.slice(1), "out");
  }

  // Place column by column; a node that would overlap a pinned or earlier box is pushed down by whole rows.
  const placed: Rect[] = [...pinned.values()].map((p) => ({ x: p.x, y: p.y, w: NODE_W, h: NODE_H }));
  for (let i = 0; i < cols.length; i++) {
    for (const id of cols[i]) {
      if (pinned.has(id)) continue;
      const x = snap(i * PITCH_X);
      let y = snap(slot.get(id)! * PITCH_Y);
      let guard = 0;
      for (;;) {
        const box = inflate({ x, y, w: NODE_W, h: NODE_H }, GRID / 2 - 1);
        if (!placed.some((r) => intersects(r, box)) || guard++ > 400) break;
        y += PITCH_Y;
      }
      placed.push({ x, y, w: NODE_W, h: NODE_H });
      result.set(id, { x, y });
    }
  }
  return result;
}

export function boundsOf(pos: ReadonlyMap<string, Pt>): Rect | null {
  if (pos.size === 0) return null;
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const p of pos.values()) {
    x0 = Math.min(x0, p.x);
    y0 = Math.min(y0, p.y);
    x1 = Math.max(x1, p.x + NODE_W);
    y1 = Math.max(y1, p.y + NODE_H);
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}
