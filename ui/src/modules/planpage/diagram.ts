// A small, deliberately limited flowchart renderer for ```mermaid / ```flow fences. Real Mermaid was evaluated and refused by the
// repository's own policy gates (see docs/design-plan-page.md), so this is the in-house subset:
//   flowchart TD|TB|BT|LR|RL   (or `graph`)
//   A[text] --> B(text) --> C{text}      nodes: [] rectangle, () rounded, (()) round, {} decision
//   A -->|label| B,  A -- label --> B    edges: -->  ---  -.->  -.-  ==>  ===
// Anything else (subgraph, style, click, classDef, init directives, HTML) is NOT interpreted: the fence is shown as plain code.
// The SVG is built node by node with createElementNS and `textContent`; no string is ever parsed as markup.

export const LIMITS = { chars: 4000, lines: 200, nodes: 60, edges: 120, label: 80, canvas: 6000, layoutMs: 120 } as const;

export type DiagramFailure = "size" | "nodes" | "edges" | "label" | "syntax" | "unsupported" | "layout";
export type Direction = "TD" | "BT" | "LR" | "RL";
export type Shape = "rect" | "round" | "circle" | "decision";
export type EdgeStyle = "solid" | "dotted" | "thick";

export interface DNode {
  id: string;
  label: string;
  shape: Shape;
}
export interface DEdge {
  from: number;
  to: number;
  label: string;
  style: EdgeStyle;
  arrow: boolean;
}
export interface Graph {
  direction: Direction;
  nodes: DNode[];
  edges: DEdge[];
}

class Fail extends Error {
  constructor(readonly why: DiagramFailure) {
    super(why);
  }
}

// controls, bidi overrides/isolates, zero-width characters, BOM: removed from labels so a label cannot hide or reorder text
const HIDDEN = /[\u0000-\u001f\u007f-\u009f\u00ad\u200b-\u200f\u2028\u2029\u202a-\u202e\u2060-\u206f\ufeff]/gu;
const ID = /^[\p{L}\p{N}_]{1,40}/u;
const UNSUPPORTED = /^(subgraph|end|style|classDef|class|click|linkStyle|direction|href|callback|call|accTitle|accDescr|title)\b/i;
// `-{2}>` is `-->` written so that a regex linter does not mistake the flowchart arrow for an HTML comment end
const EDGE = /^(?:(-{2}>|-{3}|-\.-{1}>|-\.-|={2}>|={3})(?:\|([^|]*)\|)?|-{2}\s+([^\-|>]+?)\s+(-{2}>|-{3})|={2}\s+([^=|>]+?)\s+(={2}>|={3})|-\.\s+([^.|>]+?)\s+(\.-{1}>|\.-))/u;
const SHAPES: [open: string, close: string, shape: Shape][] = [
  ["((", "))", "circle"],
  ["[", "]", "rect"],
  ["(", ")", "round"],
  ["{", "}", "decision"],
];

const clean = (s: string): string => {
  const out = s.replace(HIDDEN, "").replace(/\s+/g, " ").trim();
  if (out.length > LIMITS.label) throw new Fail("label");
  return out;
};

export function parseDiagram(source: string): Graph {
  if (source.length > LIMITS.chars) throw new Fail("size");
  const lines = source.replace(/^\ufeff/, "").split(/\r?\n|\r/);
  if (lines.length > LIMITS.lines) throw new Fail("size");
  const body = lines.map((l) => l.trim()).filter((l) => l && (!l.startsWith("%%") || l.startsWith("%%{"))); // plain comments are dropped; a directive is refused below
  const first = body.shift() ?? "";
  const head = /^(?:flowchart|graph)(?:\s+(TD|TB|BT|LR|RL))?\s*;?$/i.exec(first);
  if (!head) throw new Fail(/^%%\{|^[a-z]+Diagram\b/i.test(lines.join("\n").trim()) || first.startsWith("%%") ? "unsupported" : "syntax");
  const d = (head[1] ?? "TD").toUpperCase();
  const g: Graph = { direction: d === "TB" ? "TD" : (d as Direction), nodes: [], edges: [] };
  const index = new Map<string, number>(); // a Map: a node called __proto__ or constructor is just a name

  const node = (id: string, label: string | undefined, shape: Shape | undefined): number => {
    let at = index.get(id);
    if (at === undefined) {
      if (g.nodes.length >= LIMITS.nodes) throw new Fail("nodes");
      at = g.nodes.length;
      index.set(id, at);
      g.nodes.push({ id, label: label ?? id, shape: shape ?? "rect" });
    } else if (label !== undefined) {
      g.nodes[at] = { id, label, shape: shape ?? g.nodes[at].shape };
    }
    return at;
  };

  for (const line of body) {
    if (UNSUPPORTED.test(line) || line.startsWith("%%")) throw new Fail("unsupported");
    for (const raw of line.split(";")) {
      let rest = raw.trim();
      if (!rest) continue;
      if (UNSUPPORTED.test(rest)) throw new Fail("unsupported");
      let prev: number | undefined;
      let pending: Omit<DEdge, "from" | "to"> | undefined;
      for (;;) {
        const m = ID.exec(rest);
        if (!m) throw new Fail("syntax");
        const id = m[0];
        rest = rest.slice(id.length);
        let label: string | undefined;
        let shape: Shape | undefined;
        for (const [open, close, s] of SHAPES) {
          if (!rest.startsWith(open)) continue;
          rest = rest.slice(open.length);
          let text: string;
          const quoted = rest.startsWith('"');
          if (quoted) {
            const end = rest.indexOf('"', 1);
            if (end < 0) throw new Fail("syntax");
            text = rest.slice(1, end);
            rest = rest.slice(end + 1);
            if (!rest.startsWith(close)) throw new Fail("syntax");
          } else {
            const end = rest.indexOf(close);
            if (end < 0) throw new Fail("syntax");
            text = rest.slice(0, end);
            rest = rest.slice(end);
          }
          if (!quoted && /[[\](){}]/.test(text)) throw new Fail("syntax");
          rest = rest.slice(close.length);
          label = clean(text) || id;
          shape = s;
          break;
        }
        const at = node(id, label, shape);
        if (prev !== undefined && pending) {
          if (g.edges.length >= LIMITS.edges) throw new Fail("edges");
          g.edges.push({ from: prev, to: at, ...pending });
        }
        rest = rest.trimStart();
        if (!rest) break;
        const e = EDGE.exec(rest);
        if (!e) throw new Fail("syntax");
        const op = e[1] ?? e[4] ?? e[6] ?? e[8];
        const text = e[2] ?? e[3] ?? e[5] ?? e[7] ?? "";
        pending = { label: clean(text), style: op.startsWith("=") ? "thick" : op.includes(".") ? "dotted" : "solid", arrow: op.endsWith(">") };
        rest = rest.slice(e[0].length).trimStart();
        prev = at;
        if (!rest) throw new Fail("syntax");
      }
    }
  }
  if (g.nodes.length === 0) throw new Fail("syntax");
  return g;
}

// ---- layout ----------------------------------------------------------------------------------------------------------

export interface Placed {
  node: DNode;
  x: number;
  y: number;
  w: number;
  h: number;
  layer: number;
}
export interface Layout {
  placed: Placed[];
  width: number;
  height: number;
}

const CHAR_W = 7.2;
const PAD_X = 28;
const NODE_H = 36;
const GAP_IN = 28;
const GAP_LAYER = 52;
const MARGIN = 16;

export function layoutGraph(g: Graph, now: () => number = () => performance.now()): Layout {
  const start = now();
  const budget = () => {
    if (now() - start > LIMITS.layoutMs) throw new Fail("layout");
  };
  const n = g.nodes.length;
  const out: number[][] = Array.from({ length: n }, () => []);
  for (const e of g.edges) if (e.from !== e.to) out[e.from].push(e.to);

  // layers: longest path over the graph without its back edges (found by an iterative DFS), so cycles cannot loop forever
  const state = new Array<number>(n).fill(0);
  const dag: number[][] = Array.from({ length: n }, () => []);
  for (let s = 0; s < n; s++) {
    if (state[s]) continue;
    const stack: [number, number][] = [[s, 0]];
    state[s] = 1;
    while (stack.length) {
      budget();
      const top = stack[stack.length - 1];
      const [v, i] = top;
      if (i >= out[v].length) {
        state[v] = 2;
        stack.pop();
        continue;
      }
      top[1]++;
      const w = out[v][i];
      if (state[w] === 1) continue; // back edge: drawn, but not used for layering
      dag[v].push(w);
      if (state[w] === 0) {
        state[w] = 1;
        stack.push([w, 0]);
      }
    }
  }
  const indeg = new Array<number>(n).fill(0);
  for (const v of dag.keys()) for (const w of dag[v]) indeg[w]++;
  const layer = new Array<number>(n).fill(0);
  const queue = [...indeg.keys()].filter((v) => indeg[v] === 0);
  for (let qi = 0; qi < queue.length; qi++) {
    const v = queue[qi];
    for (const w of dag[v]) {
      layer[w] = Math.max(layer[w], layer[v] + 1);
      if (--indeg[w] === 0) queue.push(w);
    }
  }
  const depth = Math.max(...layer) + 1;
  const rows: number[][] = Array.from({ length: depth }, () => []);
  for (let v = 0; v < n; v++) rows[layer[v]].push(v);

  // order inside a layer: barycentre sweeps, a few rounds
  const pos = new Array<number>(n).fill(0);
  const reindex = () => rows.forEach((r) => r.forEach((v, i) => (pos[v] = i)));
  reindex();
  const nb = (v: number, down: boolean) => {
    const list: number[] = [];
    for (const e of g.edges) {
      if (e.from === e.to) continue;
      if (down && e.to === v && layer[e.from] < layer[v]) list.push(pos[e.from]);
      if (!down && e.from === v && layer[e.to] > layer[v]) list.push(pos[e.to]);
    }
    return list;
  };
  for (let round = 0; round < 4; round++) {
    const down = round % 2 === 0;
    for (const r of down ? rows : [...rows].reverse()) {
      budget();
      const key = new Map(r.map((v) => [v, (() => { const l = nb(v, down); return l.length ? l.reduce((a, b) => a + b, 0) / l.length : pos[v]; })()]));
      r.sort((a, b) => (key.get(a) ?? 0) - (key.get(b) ?? 0) || a - b);
      r.forEach((v, i) => (pos[v] = i));
    }
  }

  // sizes and coordinates
  const horizontal = g.direction === "LR" || g.direction === "RL";
  const sized = g.nodes.map((node) => {
    const base = Math.max(56, Math.ceil(node.label.length * CHAR_W) + PAD_X);
    const extra = node.shape === "decision" ? 28 : 0;
    return { w: node.shape === "circle" ? Math.max(base, NODE_H + 24) : base + extra, h: NODE_H + (node.shape === "decision" ? 14 : 0) };
  });
  const placed: Placed[] = new Array(n);
  const spanOf = (r: number[]) => r.reduce((a, v) => a + (horizontal ? sized[v].h : sized[v].w), 0) + GAP_IN * Math.max(0, r.length - 1);
  const widest = Math.max(...rows.map(spanOf));
  let along = MARGIN;
  rows.forEach((r) => {
    const layerSize = Math.max(...r.map((v) => (horizontal ? sized[v].w : sized[v].h)));
    let across = MARGIN + (widest - spanOf(r)) / 2;
    for (const v of r) {
      const { w, h } = sized[v];
      placed[v] = horizontal ? { node: g.nodes[v], x: along + (layerSize - w) / 2, y: across, w, h, layer: layer[v] } : { node: g.nodes[v], x: across, y: along + (layerSize - h) / 2, w, h, layer: layer[v] };
      across += (horizontal ? h : w) + GAP_IN;
    }
    along += layerSize + GAP_LAYER;
  });
  let width = Math.max(...placed.map((p) => p.x + p.w)) + MARGIN;
  let height = Math.max(...placed.map((p) => p.y + p.h)) + MARGIN;
  if (width > LIMITS.canvas || height > LIMITS.canvas) throw new Fail("layout");
  if (g.direction === "BT") for (const p of placed) p.y = height - p.y - p.h;
  if (g.direction === "RL") for (const p of placed) p.x = width - p.x - p.w;
  width = Math.ceil(width);
  height = Math.ceil(height);
  return { placed, width, height };
}

// ---- SVG ---------------------------------------------------------------------------------------------------------------

const NS = "http://www.w3.org/2000/svg";
let counter = 0;

function el<K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string | number> = {}, text?: string): SVGElementTagNameMap[K] {
  const e = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v));
  if (text !== undefined) e.textContent = text;
  return e;
}

/** The point where the line from the centre of `p` towards (tx, ty) leaves the node's box. */
function edgePoint(p: Placed, tx: number, ty: number): [number, number] {
  const cx = p.x + p.w / 2;
  const cy = p.y + p.h / 2;
  const dx = tx - cx;
  const dy = ty - cy;
  if (dx === 0 && dy === 0) return [cx, cy];
  const k = Math.min(dx === 0 ? Infinity : p.w / 2 / Math.abs(dx), dy === 0 ? Infinity : p.h / 2 / Math.abs(dy));
  return [cx + dx * k, cy + dy * k];
}

export interface DrawnDiagram {
  svg: SVGSVGElement;
  /** The edges as plain sentences for the "as text" list (and screen readers). */
  edges: string[];
  nodes: number;
}

export function drawGraph(g: Graph, layout: Layout, labels: { title: string }): DrawnDiagram {
  const id = `pp-d${++counter}`;
  const { placed, width, height } = layout;
  const svg = el("svg", { viewBox: `0 0 ${width} ${height}`, width, height, role: "img", "aria-labelledby": `${id}-t`, class: "pp-diagram" });
  const edgesText = g.edges.map((e) => `${g.nodes[e.from].label} → ${g.nodes[e.to].label}${e.label ? ` (${e.label})` : ""}`);
  svg.appendChild(el("title", { id: `${id}-t` }, labels.title));
  svg.appendChild(el("desc", {}, edgesText.join("; ")));
  const marker = el("marker", { id: `${id}-a`, viewBox: "0 0 10 10", refX: 9, refY: 5, markerWidth: 7, markerHeight: 7, orient: "auto-start-reverse" });
  marker.appendChild(el("path", { d: "M0 0 10 5 0 10z", class: "pp-arrow" }));
  const defs = el("defs");
  defs.appendChild(marker);
  svg.appendChild(defs);

  const edgeLayer = el("g", { class: "pp-edges" });
  const labelLayer = el("g", { class: "pp-edge-labels" });
  g.edges.forEach((e) => {
    const a = placed[e.from];
    const b = placed[e.to];
    const cls = `pp-edge pp-edge--${e.style}`;
    let mid: [number, number];
    if (e.from === e.to) {
      const x = a.x + a.w;
      const y = a.y + a.h / 2;
      edgeLayer.appendChild(el("path", { d: `M${x} ${y - 6} C${x + 30} ${y - 22} ${x + 30} ${y + 22} ${x} ${y + 6}`, class: cls, fill: "none", ...(e.arrow ? { "marker-end": `url(#${id}-a)` } : {}) }));
      mid = [x + 24, y];
    } else {
      const skip = Math.abs(a.layer - b.layer) > 1;
      const acx = a.x + a.w / 2, acy = a.y + a.h / 2, bcx = b.x + b.w / 2, bcy = b.y + b.h / 2;
      if (skip) {
        // an edge over several layers bows out sideways so it does not run through the boxes between
        const dx = bcx - acx, dy = bcy - acy, len = Math.hypot(dx, dy) || 1;
        const ox = (-dy / len) * 90, oy = (dx / len) * 90;
        const cx = Math.min(width - 8, Math.max(8, (acx + bcx) / 2 + ox)), cy = Math.min(height - 8, Math.max(8, (acy + bcy) / 2 + oy));
        const [x1, y1] = edgePoint(a, cx, cy);
        const [x2, y2] = edgePoint(b, cx, cy);
        mid = [0.25 * x1 + 0.5 * cx + 0.25 * x2, 0.25 * y1 + 0.5 * cy + 0.25 * y2];
        edgeLayer.appendChild(el("path", { d: `M${x1.toFixed(1)} ${y1.toFixed(1)} Q${cx.toFixed(1)} ${cy.toFixed(1)} ${x2.toFixed(1)} ${y2.toFixed(1)}`, class: cls, fill: "none", ...(e.arrow ? { "marker-end": `url(#${id}-a)` } : {}) }));
      } else {
        const [x1, y1] = edgePoint(a, bcx, bcy);
        const [x2, y2] = edgePoint(b, acx, acy);
        mid = [(x1 + x2) / 2, (y1 + y2) / 2];
        edgeLayer.appendChild(el("path", { d: `M${x1.toFixed(1)} ${y1.toFixed(1)} L${x2.toFixed(1)} ${y2.toFixed(1)}`, class: cls, fill: "none", ...(e.arrow ? { "marker-end": `url(#${id}-a)` } : {}) }));
      }
    }
    if (e.label) labelLayer.appendChild(el("text", { x: mid[0].toFixed(1), y: (mid[1] - 4).toFixed(1), class: "pp-edge-label", "text-anchor": "middle" }, e.label));
  });
  svg.appendChild(edgeLayer);

  const nodeLayer = el("g", { class: "pp-nodes" });
  for (const p of placed) {
    const grp = el("g", { class: `pp-node pp-node--${p.node.shape}` });
    const { x, y, w, h } = p;
    if (p.node.shape === "decision") grp.appendChild(el("polygon", { points: `${x + w / 2},${y} ${x + w},${y + h / 2} ${x + w / 2},${y + h} ${x},${y + h / 2}`, class: "pp-shape" }));
    else if (p.node.shape === "circle") grp.appendChild(el("rect", { x, y, width: w, height: h, rx: h / 2, ry: h / 2, class: "pp-shape" }));
    else grp.appendChild(el("rect", { x, y, width: w, height: h, rx: p.node.shape === "round" ? 14 : 4, ry: p.node.shape === "round" ? 14 : 4, class: "pp-shape" }));
    grp.appendChild(el("text", { x: x + w / 2, y: y + h / 2, class: "pp-label", "text-anchor": "middle", "dominant-baseline": "central" }, p.node.label));
    nodeLayer.appendChild(grp);
  }
  svg.appendChild(nodeLayer);
  svg.appendChild(labelLayer);
  return { svg, edges: edgesText, nodes: placed.length };
}

export type DiagramResult = ({ ok: true } & DrawnDiagram) | { ok: false; reason: DiagramFailure };

/** Parse, lay out and draw. Never throws: any failure is a reason, and the caller shows the fence as plain code. */
export function renderDiagram(source: string, labels: { title: string }): DiagramResult {
  try {
    const g = parseDiagram(source);
    return { ok: true, ...drawGraph(g, layoutGraph(g), labels) };
  } catch (e) {
    return { ok: false, reason: e instanceof Fail ? e.why : "syntax" };
  }
}
