// WCAG check of the colour pairs the canvas draws, against the app's real theme tokens in both themes.
// @ts-expect-error node built-in (the ui package has no node typings)
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
// Read from disk: under vitest a `?raw` import of a .css file comes back empty.
const read = (file: string): string => readFileSync(new URL(file, import.meta.url), "utf8"); // a variable: Vite rewrites a literal `new URL(.., import.meta.url)` into an asset URL
const tokens = read("../../../theme/tokens.css");

type Rgba = [number, number, number, number];
const block = (start: string): Map<string, string> => {
  const from = tokens.indexOf(start);
  const body = tokens.slice(from, tokens.indexOf("\n}", from));
  const m = new Map<string, string>();
  for (const x of body.matchAll(/--([\w-]+):\s*([^;]+);/g)) m.set(x[1], x[2].trim());
  return m;
};
const themes = { dark: block(':root,\n[data-theme="dark"]'), light: block('[data-theme="light"] {') };

function parse(v: string, vars: Map<string, string>): Rgba {
  const ref = v.match(/^var\(--([\w-]+)\)$/);
  if (ref) return parse(vars.get(ref[1])!, vars);
  const hex = v.match(/^#([0-9a-f]{6})$/i);
  if (hex) return [parseInt(hex[1].slice(0, 2), 16), parseInt(hex[1].slice(2, 4), 16), parseInt(hex[1].slice(4), 16), 1];
  const rgba = v.match(/^rgba?\(([^)]+)\)$/);
  if (rgba) {
    const p = rgba[1].split(",").map((s) => parseFloat(s));
    return [p[0], p[1], p[2], p[3] ?? 1];
  }
  throw new Error(`cannot parse ${v}`);
}
const over = (top: Rgba, bottom: Rgba): Rgba => [0, 1, 2].map((i) => top[i] * top[3] + bottom[i] * (1 - top[3])).concat(1) as Rgba;
const lum = (c: Rgba) => {
  const f = (x: number) => ((x /= 255) <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4);
  return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
};
const ratio = (a: Rgba, b: Rgba) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

for (const [name, vars] of Object.entries(themes)) {
  const c = (tok: string, bg?: string): Rgba => {
    const v = parse(`var(--${tok})`, vars);
    return bg ? over(v, parse(`var(--${bg})`, vars)) : v;
  };
  describe(`contrast (${name})`, () => {
    // [foreground token, background token, minimum ratio, what]
    const text: [string, string, number, string][] = [
      ["info", "surface-2", 4.5, "agent kind label on the card"],
      ["text-2", "surface-2", 4.5, "script kind label and hints on the card"],
      ["warn", "surface-2", 4.5, "human gate kind label"],
      ["accent-text", "surface-2", 4.5, "join kind label"],
      ["ok", "surface-2", 4.5, "deliver kind label"],
      ["text-1", "surface-2", 7, "step title"],
      ["text-1", "surface-4", 4.5, "chip text"],
      ["accent-text", "surface-4", 4.5, "role chip text"],
      ["danger", "surface-1", 4.5, "return edge label"],
      ["ok", "surface-1", 4.5, "approved edge label"],
      ["text-1", "surface-1", 4.5, "edge label"],
      ["text-on-accent", "danger-solid", 4.5, "error badge"],
      ["text-2", "surface-pane", 4.5, "panel hints"],
      ["accent-text", "surface-1", 4.5, "band label"],
    ];
    for (const [fg, bg, min, what] of text) it(`${what}: ${fg} on ${bg} is at least ${min}:1`, () => expect(ratio(c(fg), c(bg))).toBeGreaterThanOrEqual(min));

    it("status pills keep their text readable on their tinted fills", () => {
      for (const tone of ["info", "warn", "ok", "danger"]) expect(ratio(c("text-1"), over(c(`${tone}-subtle`), c("surface-1")))).toBeGreaterThanOrEqual(4.5);
    });
    it("edge lines and node outlines reach 3:1 against the canvas (non-text contrast)", () => {
      for (const line of ["text-3", "danger", "ok", "info", "warn", "accent-text"]) expect(ratio(c(line), c("surface-1"))).toBeGreaterThanOrEqual(3);
    });
    it("the focus ring and selection outline reach 3:1", () => expect(ratio(c("accent"), c("surface-1"))).toBeGreaterThanOrEqual(3));
    it("the warning badge (a warn-coloured triangle and glyph on the card) is readable", () => expect(ratio(c("warn"), c("surface-2"))).toBeGreaterThanOrEqual(4.5));
  });
}
