// Pan and zoom maths. `screen = world * k + (x, y)`. All functions are pure.
import type { Pt, Rect } from "./geometry";

export interface View {
  x: number;
  y: number;
  k: number;
}
export interface Size {
  w: number;
  h: number;
}

export const MIN_K = 0.15;
export const MAX_K = 2.5;
export const ZOOM_STEP = 1.2;
export const clampK = (k: number): number => Math.max(MIN_K, Math.min(MAX_K, k));

export const toWorld = (v: View, p: Pt): Pt => ({ x: (p.x - v.x) / v.k, y: (p.y - v.y) / v.k });
export const toScreen = (v: View, p: Pt): Pt => ({ x: p.x * v.k + v.x, y: p.y * v.k + v.y });

/** Zoom by `factor` keeping the world point under `at` (screen) fixed. */
export function zoomAt(v: View, at: Pt, factor: number): View {
  const k = clampK(v.k * factor);
  const f = k / v.k;
  return { k, x: at.x - (at.x - v.x) * f, y: at.y - (at.y - v.y) * f };
}

export const panBy = (v: View, dx: number, dy: number): View => ({ ...v, x: v.x + dx, y: v.y + dy });

/** The view that shows `bounds` entirely, centred, with `pad` screen pixels around. An empty graph gives the origin at 100%. */
export function fit(bounds: Rect | null, size: Size, pad = 56, maxK = 1.1, minK = 0): View {
  if (!bounds || size.w <= 0 || size.h <= 0) return { x: pad, y: pad, k: 1 };
  const natural = Math.min(maxK, (size.w - 2 * pad) / Math.max(1, bounds.w), (size.h - 2 * pad) / Math.max(1, bounds.h));
  const k = clampK(Math.max(minK, natural));
  // A floor larger than the natural zoom means the graph does not fit: show its start (top left) at a readable size.
  if (k > natural + 1e-9) return { k, x: pad - bounds.x * k, y: Math.max(pad, (size.h - bounds.h * k) / 2) - bounds.y * k };
  return { k, x: (size.w - bounds.w * k) / 2 - bounds.x * k, y: (size.h - bounds.h * k) / 2 - bounds.y * k };
}

/** Put the world point `p` in the middle of the screen. */
export const centerOn = (v: View, p: Pt, size: Size): View => ({ ...v, x: size.w / 2 - p.x * v.k, y: size.h / 2 - p.y * v.k });

/** The part of the world that is on screen. */
export function visibleWorld(v: View, size: Size): Rect {
  return { x: -v.x / v.k, y: -v.y / v.k, w: size.w / v.k, h: size.h / v.k };
}

/** Wheel gesture: pinch and ctrl/cmd+wheel zoom (deltaY is exponential), everything else pans. */
export function wheelView(v: View, e: { deltaX: number; deltaY: number; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }, at: Pt): View {
  if (e.ctrlKey || e.metaKey) return zoomAt(v, at, Math.exp(-e.deltaY * 0.01));
  if (e.shiftKey && e.deltaX === 0) return panBy(v, -e.deltaY, 0);
  return panBy(v, -e.deltaX, -e.deltaY);
}
