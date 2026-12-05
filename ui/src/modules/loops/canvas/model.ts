// Read-only helpers over a LoopDef: lookups, the forward graph and the derived stages. The stage rule mirrors
// `crates/loops/src/stages.rs` (layer = longest path of forward edges from a start; return edges ignored), so the canvas
// bands and the run view columns agree. Nothing here writes: every edit goes through ops.ts.
import type { Edge, EdgeKind, LoopDef, Node, NodeSpec } from "../../../bindings/loops";

export type NodeKind = NodeSpec["type"];
export const NODE_KINDS: readonly NodeKind[] = ["agent", "script", "humanGate", "join", "deliver"];
export const EDGE_KINDS: readonly EdgeKind[] = ["success", "failure", "always", "approved", "rejected", "return"];
export const MAX_RETURN_ATTEMPTS = 5;
export const DEFAULT_RETURN_ATTEMPTS = 2;

/** `[a-z0-9-]{1,32}`, the id rule of the backend. */
export const validId = (s: string): boolean => /^[a-z0-9-]{1,32}$/.test(s);

export const isReturn = (e: Edge): boolean => e.kind === "return";

export interface Index {
  def: LoopDef;
  nodes: Map<string, Node>;
  edges: Map<string, Edge>;
  /** Forward (non-return) successors / predecessors, in edge order. */
  out: Map<string, string[]>;
  inn: Map<string, string[]>;
  /** Every edge touching a node. */
  touching: Map<string, Edge[]>;
}

export function indexOf(def: LoopDef): Index {
  const nodes = new Map<string, Node>();
  const edges = new Map<string, Edge>();
  const out = new Map<string, string[]>();
  const inn = new Map<string, string[]>();
  const touching = new Map<string, Edge[]>();
  for (const n of def.nodes) {
    nodes.set(n.id, n);
    out.set(n.id, []);
    inn.set(n.id, []);
    touching.set(n.id, []);
  }
  for (const e of def.edges) {
    edges.set(e.id, e);
    touching.get(e.from)?.push(e);
    if (e.to !== e.from) touching.get(e.to)?.push(e);
    if (!isReturn(e) && nodes.has(e.from) && nodes.has(e.to)) {
      out.get(e.from)!.push(e.to);
      inn.get(e.to)!.push(e.from);
    }
  }
  return { def, nodes, edges, out, inn, touching };
}

/** Kahn order over forward edges; `null` when they contain a cycle (the loop is not valid). */
export function topo(ix: Index): string[] | null {
  const deg = new Map<string, number>();
  for (const n of ix.def.nodes) deg.set(n.id, ix.inn.get(n.id)!.length);
  const queue = ix.def.nodes.filter((n) => deg.get(n.id) === 0).map((n) => n.id);
  const order: string[] = [];
  for (let i = 0; i < queue.length; i++) {
    const id = queue[i];
    order.push(id);
    for (const t of ix.out.get(id)!) {
      const d = deg.get(t)! - 1;
      deg.set(t, d);
      if (d === 0) queue.push(t);
    }
  }
  return order.length === ix.def.nodes.length ? order : null;
}

/** Layer of every node: the longest forward path from a start. A cyclic forward graph (invalid) falls back to a DFS that ignores the edge closing a cycle, so the canvas still draws something. */
export function layers(ix: Index): Map<string, number> {
  const layer = new Map<string, number>();
  const order = topo(ix);
  if (order) {
    for (const id of order) layer.set(id, 0);
    for (const id of order) for (const t of ix.out.get(id)!) layer.set(t, Math.max(layer.get(t)!, layer.get(id)! + 1));
    return layer;
  }
  // Fallback: depth by DFS from the nodes without incoming edges (or the first node), skipping edges to nodes on the stack.
  const state = new Map<string, 1 | 2>();
  const visit = (id: string, depth: number) => {
    if (state.get(id) === 1) return;
    layer.set(id, Math.max(layer.get(id) ?? 0, depth));
    if (state.get(id) === 2 && (layer.get(id) ?? 0) > depth) return;
    state.set(id, 1);
    for (const t of ix.out.get(id)!) if (state.get(t) !== 1) visit(t, depth + 1);
    state.set(id, 2);
  };
  const starts = ix.def.nodes.filter((n) => ix.inn.get(n.id)!.length === 0);
  for (const n of starts.length ? starts : ix.def.nodes.slice(0, 1)) visit(n.id, 0);
  for (const n of ix.def.nodes) if (!layer.has(n.id)) visit(n.id, 0);
  return layer;
}

export interface StageView {
  index: number;
  nodes: string[];
}

/** The stages, in the backend's shape (also for a cyclic graph, where the backend returns none). */
export function stagesOf(ix: Index): StageView[] {
  const l = layers(ix);
  const max = Math.max(-1, ...l.values());
  const out: StageView[] = [];
  for (let i = 0; i <= max; i++) out.push({ index: i, nodes: ix.def.nodes.filter((n) => l.get(n.id) === i).map((n) => n.id) });
  return out;
}

/** Nodes that can reach `target` through forward edges (target itself excluded). */
export function ancestors(ix: Index, target: string): Set<string> {
  const seen = new Set<string>();
  const stack = [...(ix.inn.get(target) ?? [])];
  while (stack.length) {
    const id = stack.pop()!;
    if (seen.has(id)) continue;
    seen.add(id);
    stack.push(...(ix.inn.get(id) ?? []));
  }
  return seen;
}

/** Nodes reachable from `from` through forward edges (itself excluded). */
export function descendants(ix: Index, from: string): Set<string> {
  const seen = new Set<string>();
  const stack = [...(ix.out.get(from) ?? [])];
  while (stack.length) {
    const id = stack.pop()!;
    if (seen.has(id)) continue;
    seen.add(id);
    stack.push(...(ix.out.get(id) ?? []));
  }
  return seen;
}

/** The steps a return edge restarts: its target and everything forward-reachable from it that reaches the edge's source. */
export function returnBody(ix: Index, e: Edge): Set<string> {
  const body = new Set<string>([e.to]);
  const down = descendants(ix, e.to);
  const up = ancestors(ix, e.from);
  for (const id of down) if (id === e.from || up.has(id)) body.add(id);
  body.add(e.from);
  return body;
}

export const kindLabelKey = (k: NodeKind) => `loops.canvas.kind.${k}` as const;

export function nodeTitle(n: Node): string {
  return n.title && n.title.trim() ? n.title : n.id;
}
