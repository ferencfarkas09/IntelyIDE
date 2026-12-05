// Keyboard navigation between steps and the keyboard "link mode". Pure state and helpers; the store wires them to keys.
import type { EdgeKind } from "../../../bindings/loops";
import { center, rectOf, type Pt } from "./geometry";
import { legalKinds, legalTargets } from "./rules";
import type { LoopDef } from "../../../bindings/loops";
import { indexOf } from "./model";

export type Dir = "left" | "right" | "up" | "down";

/**
 * The step to move the focus to for an arrow key: among the steps in that half-plane (within 60 degrees of the axis) the one
 * with the smallest weighted distance, so Right from a box goes to the box on its right and not to a distant one above.
 */
export function neighbour(pos: ReadonlyMap<string, Pt>, from: string, dir: Dir): string | null {
  const a0 = pos.get(from);
  if (!a0) return null;
  const a = center(rectOf(a0));
  let best: string | null = null;
  let bestScore = Infinity;
  for (const [id, p] of pos) {
    if (id === from) continue;
    const b = center(rectOf(p));
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const along = dir === "right" ? dx : dir === "left" ? -dx : dir === "down" ? dy : -dy;
    const across = dir === "left" || dir === "right" ? Math.abs(dy) : Math.abs(dx);
    if (along <= 1 || across > along * 1.73) continue;
    const score = along + across * 2;
    if (score < bestScore || (score === bestScore && best !== null && id < best)) {
      bestScore = score;
      best = id;
    }
  }
  return best;
}

/** Reading order (columns left to right, then top to bottom): the order Tab-less "next step" keys use. */
export function readingOrder(pos: ReadonlyMap<string, Pt>): string[] {
  return [...pos.entries()].sort((a, b) => a[1].x - b[1].x || a[1].y - b[1].y || (a[0] < b[0] ? -1 : 1)).map(([id]) => id);
}

export interface LinkState {
  from: string;
  /** Steps that can be linked to, in reading order. */
  targets: string[];
  index: number;
  kind: EdgeKind;
}

/** Starts link mode on `from`; `null` when nothing can be linked from it. */
export function startLink(def: LoopDef, from: string, pos: ReadonlyMap<string, Pt>): LinkState | null {
  const ix = indexOf(def);
  const order = readingOrder(pos);
  const targets = legalTargets(ix, from).sort((a, b) => order.indexOf(a) - order.indexOf(b));
  if (!targets.length) return null;
  // Start on the nearest target to the right (the usual next step), else the first.
  const here = pos.get(from)?.x ?? 0;
  const idx = Math.max(0, targets.findIndex((id) => (pos.get(id)?.x ?? 0) > here));
  return { from, targets, index: idx, kind: legalKinds(ix, from, targets[idx])[0] };
}

export function linkMove(def: LoopDef, s: LinkState, delta: 1 | -1): LinkState {
  const index = (s.index + delta + s.targets.length) % s.targets.length;
  const kinds = legalKinds(def, s.from, s.targets[index]);
  return { ...s, index, kind: kinds.includes(s.kind) ? s.kind : kinds[0] };
}

/** Steps through the kinds that are legal towards the current target. */
export function linkCycleKind(def: LoopDef, s: LinkState): LinkState {
  const kinds = legalKinds(def, s.from, s.targets[s.index]);
  if (kinds.length < 2) return s;
  return { ...s, kind: kinds[(kinds.indexOf(s.kind) + 1) % kinds.length] };
}
