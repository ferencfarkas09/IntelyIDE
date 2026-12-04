// Every edit the canvas makes is a pure function LoopDef -> LoopDef (never mutating). Untouched nodes and edges keep their
// object identity and every field, including ones this version does not know, so a loop round-trips through the canvas
// unchanged apart from `node.layout` (the only thing the canvas writes about geometry). Illegal edits return `null`.
import type { AgentSpec, Edge, EdgeKind, Layout, LoopDef, Node, NodeSpec } from "../../../bindings/loops";
import { GRID, snap, snapPt, type Pt } from "./geometry";
import { autoLayout, manualPositions, resolvePositions } from "./layout";
import { DEFAULT_RETURN_ATTEMPTS, MAX_RETURN_ATTEMPTS, validId, type NodeKind } from "./model";
import { legalKinds, whyNot } from "./rules";

/** The backend's hard limits (crates/loops/src/model.rs). The canvas refuses to grow past them. */
export const LIMITS = { nodes: 64, edges: 256 } as const;

export function freshId(prefix: string, taken: ReadonlySet<string>): string {
  const base = prefix.replace(/[^a-z0-9-]/g, "").slice(0, 24) || "n";
  for (let i = 1; ; i++) {
    const id = `${base}-${i}`;
    if (!taken.has(id)) return id;
  }
}
const takenNodeIds = (def: LoopDef) => new Set(def.nodes.map((n) => n.id));
const takenEdgeIds = (def: LoopDef) => new Set(def.edges.map((e) => e.id));

export function defaultSpec(kind: NodeKind, def: LoopDef): NodeSpec {
  switch (kind) {
    case "agent":
      return { type: "agent", prompt: "", role: "coder", provider: "claude", model: "claude-sonnet-5-5", place: { kind: "local" }, timeoutSecs: 900, tokenBudget: 200000 };
    case "script":
      return { type: "script", argv: ["make", "test"], timeoutSecs: 600 };
    case "humanGate":
      return { type: "humanGate", message: "Please review the results." };
    case "join":
      return { type: "join", mode: "all" };
    case "deliver": {
      const last = [...def.nodes].reverse().find((n) => n.spec.type === "agent" || n.spec.type === "script");
      return { type: "deliver", title: "Deliver", from: last?.id ?? "" };
    }
  }
}

const idPrefix: Record<NodeKind, string> = { agent: "agent", script: "script", humanGate: "gate", join: "join", deliver: "deliver" };

/** Adds a step at a world position (snapped). `null` when the loop is full. */
export function addNode(def: LoopDef, kind: NodeKind, at: Pt): { def: LoopDef; id: string } | null {
  if (def.nodes.length >= LIMITS.nodes) return null;
  const id = freshId(idPrefix[kind], takenNodeIds(def));
  const p = snapPt(at);
  const node: Node = { id, layout: { x: p.x, y: p.y }, spec: defaultSpec(kind, def) };
  return { def: { ...def, nodes: [...def.nodes, node] }, id };
}

const withLayout = (n: Node, p: Pt): Node => (n.layout && n.layout.x === p.x && n.layout.y === p.y ? n : { ...n, layout: { ...(n.layout as Layout | undefined), x: p.x, y: p.y } });

/** Stores the position of every given node (and nothing else). */
export function setPositions(def: LoopDef, pos: ReadonlyMap<string, Pt>): LoopDef {
  let changed = false;
  const nodes = def.nodes.map((n) => {
    const p = pos.get(n.id);
    if (!p) return n;
    const next = withLayout(n, p);
    changed ||= next !== n;
    return next;
  });
  return changed ? { ...def, nodes } : def;
}

/** Moves nodes by a world delta, snapped to the grid. Nodes that were never placed are fixed where they are drawn first, so nothing else jumps. */
export function moveNodes(def: LoopDef, ids: ReadonlySet<string>, dx: number, dy: number, grid = GRID): LoopDef {
  const resolved = resolvePositions(def);
  const next = new Map<string, Pt>();
  for (const n of def.nodes) {
    const at = resolved.get(n.id)!;
    if (ids.has(n.id)) next.set(n.id, { x: snap(at.x + dx, grid), y: snap(at.y + dy, grid) });
    else if (!n.layout || typeof n.layout.x !== "number" || typeof n.layout.y !== "number") next.set(n.id, at);
  }
  return setPositions(def, next);
}

/** Arranges nodes automatically. `keepManual`: only nodes without a stored position move; otherwise every position is reset. */
export function arrange(def: LoopDef, keepManual = true, only?: ReadonlySet<string>): LoopDef {
  let pinned = keepManual ? manualPositions(def) : new Map<string, Pt>();
  if (only) {
    const resolved = resolvePositions(def);
    pinned = new Map([...resolved].filter(([id]) => !only.has(id)));
  }
  return setPositions(def, autoLayout(def, pinned));
}

export function addEdge(def: LoopDef, from: string, to: string, kind?: EdgeKind): { def: LoopDef; id: string } | null {
  if (def.edges.length >= LIMITS.edges) return null;
  const k = kind ?? legalKinds(def, from, to)[0];
  if (!k || whyNot(def, from, to, k) !== "none") return null;
  const id = freshId(k === "return" ? "r" : "e", takenEdgeIds(def));
  const edge: Edge = k === "return" ? { id, from, to, kind: k, maxAttempts: DEFAULT_RETURN_ATTEMPTS } : { id, from, to, kind: k };
  return { def: { ...def, edges: [...def.edges, edge] }, id };
}

/** Changes the kind of an edge if the new kind is legal for it; the attempts follow the kind (only a return has them). */
export function setEdgeKind(def: LoopDef, id: string, kind: EdgeKind): LoopDef | null {
  const e = def.edges.find((x) => x.id === id);
  if (!e) return null;
  if (e.kind === kind) return def;
  if (whyNot(def, e.from, e.to, kind, id) !== "none") return null;
  const { maxAttempts: _drop, ...rest } = e;
  const next: Edge = kind === "return" ? { ...rest, kind, maxAttempts: e.maxAttempts ?? DEFAULT_RETURN_ATTEMPTS } : { ...rest, kind };
  return { ...def, edges: def.edges.map((x) => (x.id === id ? next : x)) };
}

export function setMaxAttempts(def: LoopDef, id: string, n: number): LoopDef {
  const v = Math.max(1, Math.min(MAX_RETURN_ATTEMPTS, Math.round(n)));
  return { ...def, edges: def.edges.map((e) => (e.id === id && e.kind === "return" && e.maxAttempts !== v ? { ...e, maxAttempts: v } : e)) };
}

export function updateNode(def: LoopDef, id: string, patch: { title?: string | null; spec?: Partial<AgentSpec> & Record<string, unknown> }): LoopDef {
  return {
    ...def,
    nodes: def.nodes.map((n) => {
      if (n.id !== id) return n;
      const next: Node = { ...n };
      if (patch.title !== undefined) {
        if (patch.title === null || patch.title === "") delete next.title;
        else next.title = patch.title;
      }
      if (patch.spec) next.spec = { ...n.spec, ...patch.spec } as NodeSpec;
      return next;
    }),
  };
}

/** Deletes steps (with every edge touching them) and edges. Ids no longer in the graph are ignored. */
export function removeItems(def: LoopDef, nodeIds: ReadonlySet<string>, edgeIds: ReadonlySet<string> = new Set()): LoopDef {
  if (!nodeIds.size && !edgeIds.size) return def;
  return {
    ...def,
    nodes: def.nodes.filter((n) => !nodeIds.has(n.id)),
    edges: def.edges.filter((e) => !edgeIds.has(e.id) && !nodeIds.has(e.from) && !nodeIds.has(e.to)),
  };
}

// ---- clipboard ----------------------------------------------------------------------------------------------------

export interface Clip {
  kind: "intely-loop-selection";
  v: 1;
  nodes: Node[];
  edges: Edge[];
}

const clone = <T,>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

/** The selected steps and the edges between them, as a detached copy. */
export function copyItems(def: LoopDef, ids: ReadonlySet<string>): Clip {
  const nodes = def.nodes.filter((n) => ids.has(n.id));
  const edges = def.edges.filter((e) => ids.has(e.from) && ids.has(e.to));
  return { kind: "intely-loop-selection", v: 1, nodes: clone(nodes), edges: clone(edges) };
}

export const clipToText = (c: Clip): string => JSON.stringify(c);

/** Parses clipboard text defensively (it is untrusted); `null` when it is not a selection of this editor. */
export function clipFromText(text: string): Clip | null {
  if (text.length > 2_000_000) return null;
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  const o = v as Partial<Clip> | null;
  if (!o || o.kind !== "intely-loop-selection" || o.v !== 1 || !Array.isArray(o.nodes) || !Array.isArray(o.edges)) return null;
  if (o.nodes.length > LIMITS.nodes || o.edges.length > LIMITS.edges) return null;
  const kinds = new Set<string>(["agent", "script", "humanGate", "join", "deliver"]);
  const ekinds = new Set<string>(["success", "failure", "always", "approved", "rejected", "return"]);
  for (const n of o.nodes) if (!n || typeof n !== "object" || typeof n.id !== "string" || !validId(n.id) || !n.spec || !kinds.has((n.spec as { type?: string }).type ?? "")) return null;
  for (const e of o.edges) if (!e || typeof e !== "object" || typeof e.id !== "string" || typeof e.from !== "string" || typeof e.to !== "string" || !ekinds.has(e.kind)) return null;
  return { kind: "intely-loop-selection", v: 1, nodes: clone(o.nodes), edges: clone(o.edges) };
}

/** Inserts a clip with fresh ids, shifted by `shift` (world). Edges and a delivery's `from` follow the new ids. `null` when it would not fit. */
export function pasteClip(def: LoopDef, clip: Clip, shift: Pt, at?: Pt): { def: LoopDef; ids: string[] } | null {
  if (!clip.nodes.length) return null;
  if (def.nodes.length + clip.nodes.length > LIMITS.nodes || def.edges.length + clip.edges.length > LIMITS.edges) return null;
  const nodeIds = takenNodeIds(def);
  const edgeIds = takenEdgeIds(def);
  const map = new Map<string, string>();
  for (const n of clip.nodes) {
    const prefix = n.id.replace(/-\d+$/, "");
    const id = freshId(prefix, nodeIds);
    nodeIds.add(id);
    map.set(n.id, id);
  }
  const resolved = resolvePositions({ ...def, nodes: clip.nodes });
  const first = clip.nodes[0] && resolved.get(clip.nodes[0].id);
  const off = at && first ? { x: at.x - first.x, y: at.y - first.y } : shift;
  const nodes = clip.nodes.map((n): Node => {
    const p = resolved.get(n.id)!;
    const spec = n.spec.type === "deliver" && map.has(n.spec.from) ? { ...n.spec, from: map.get(n.spec.from)! } : n.spec;
    return { ...clone(n), id: map.get(n.id)!, spec: clone(spec), layout: { x: snap(p.x + off.x), y: snap(p.y + off.y) } };
  });
  const edges = clip.edges
    .filter((e) => map.has(e.from) && map.has(e.to))
    .map((e): Edge => {
      const id = freshId(e.kind === "return" ? "r" : "e", edgeIds);
      edgeIds.add(id);
      return { ...clone(e), id, from: map.get(e.from)!, to: map.get(e.to)! };
    });
  return { def: { ...def, nodes: [...def.nodes, ...nodes], edges: [...def.edges, ...edges] }, ids: nodes.map((n) => n.id) };
}

export const duplicateItems = (def: LoopDef, ids: ReadonlySet<string>): { def: LoopDef; ids: string[] } | null => pasteClip(def, copyItems(def, ids), { x: GRID * 2, y: GRID * 2 });
