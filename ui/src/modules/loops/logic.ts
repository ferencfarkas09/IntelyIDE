// Pure helpers of the Loops window: editing a loop as an ordered step list, the run view's derived numbers, and wording helpers.
// No Solid, no IPC: everything here is tested without a screen (`logic.test.ts`).
import type { AgentSpec, ApprovalMode, DeliverSpec, DeliverableMeta, Edge, EdgeKind, GateSpec, JoinSpec, LoopDef, LoopMode, Node, NodeSpec, NodeState, NodeStatus, NodeType, RunState, RunStatus, ScriptSpec, Stage } from "./types";

export const MAX_NODES = 64;
export const NODE_TYPES: readonly NodeType[] = ["agent", "script", "humanGate", "join", "deliver"];
export const ID_RE = /^[a-z0-9-]{1,32}$/;

/** The three modes the editor offers, in the order of the dropdown: what the person sees, and the engine's wire name. */
export const MODE_CHOICES: readonly { mode: LoopMode; label: "loops.mode.ask" | "loops.mode.edit" | "loops.mode.automatic" }[] = [
  { mode: "ask", label: "loops.mode.ask" },
  { mode: "edit", label: "loops.mode.edit" },
  { mode: "automatic", label: "loops.mode.automatic" },
];

export const PROVIDERS: readonly { id: string; models: readonly string[] }[] = [
  { id: "claude", models: ["claude-sonnet-5-5", "claude-opus-5-5", "claude-haiku-5-5"] },
  { id: "codex", models: [] },
  { id: "gemini", models: [] },
  { id: "copilot", models: [] },
];

// ---- ids --------------------------------------------------------------------------------------------------------------------

/** `base-2`, `base-3`, ... the first id of the form that is free (ids are `[a-z0-9-]{1,32}`). */
export function uniqueId(base: string, taken: Iterable<string>): string {
  const used = new Set(taken);
  const clean = base.toLowerCase().replace(/[^a-z0-9-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 26) || "step";
  if (!used.has(clean)) return clean;
  for (let n = 2; n < 1000; n++) {
    const id = `${clean}-${n}`;
    if (!used.has(id)) return id;
  }
  return `${clean}-${used.size + 1}`;
}

/** An id for a title the person typed (`Build the thing` -> `build-the-thing`). */
export const idFromTitle = (title: string, taken: Iterable<string>): string => uniqueId(title, taken);

// ---- new steps --------------------------------------------------------------------------------------------------------------

export function defaultSpec(type: NodeType, def: LoopDef): NodeSpec {
  switch (type) {
    case "agent":
      return { type, prompt: "", role: "coder", provider: "claude", model: "claude-sonnet-5-5", place: { kind: "local" }, approval: null, timeoutSecs: 900, tokenBudget: 200000, writes: [] } satisfies AgentSpec;
    case "script":
      return { type, argv: [""], stdin: null, env: [], timeoutSecs: 600, writes: [] } satisfies ScriptSpec;
    case "humanGate":
      return { type, message: "" } satisfies GateSpec;
    case "join":
      return { type, mode: "all" } satisfies JoinSpec;
    case "deliver": {
      const last = [...def.nodes].reverse().find((n) => n.spec.type === "agent" || n.spec.type === "script");
      return { type, title: "", from: last?.id ?? "" } satisfies DeliverSpec;
    }
  }
}

/** The start of the id a new step gets (`humanGate` reads better as `gate`). */
const ID_BASE: Record<NodeType, string> = { agent: "agent", script: "script", humanGate: "approval", join: "join", deliver: "deliver" };

export function newNode(def: LoopDef, type: NodeType, title = ""): Node {
  const id = uniqueId(title || ID_BASE[type], def.nodes.map((n) => n.id));
  return { id, title, layout: { x: def.nodes.length * 260, y: 0 }, spec: defaultSpec(type, def) };
}

export function emptyLoop(taken: Iterable<string> = []): LoopDef {
  return { schema: 1, id: uniqueId("new-loop", taken), name: "", description: "", inputs: [], approval: "ask", budget: { maxTokens: 600000, maxSeconds: 5400 }, nodes: [], edges: [] };
}

// ---- the step list as an ordered chain --------------------------------------------------------------------------------------

/** The kind of the edge that leaves a step on its way to the next one in the list. */
export const chainKind = (n: Node): EdgeKind => (n.spec.type === "humanGate" ? "approved" : "success");

const isChainEdge = (e: Edge, def: LoopDef): boolean => {
  const i = def.nodes.findIndex((n) => n.id === e.from);
  return i >= 0 && def.nodes[i + 1]?.id === e.to && e.kind === chainKind(def.nodes[i]);
};

/**
 * Whether the loop is a plain list: every forward edge joins two neighbours with the kind that follows the step, and nothing
 * is parallel. A loop with branches, joins or failure paths is shown in order but its connections are not edited here
 * (the canvas will).
 */
export function isLinear(def: LoopDef): boolean {
  if (def.nodes.some((n) => n.spec.type === "join")) return false;
  return def.edges.filter((e) => e.kind !== "return").every((e) => isChainEdge(e, def));
}

/** The loop's own order, with the ids of the forward edges kept where they still fit. */
export function rebuildChain(def: LoopDef): LoopDef {
  const taken = new Set(def.edges.map((e) => e.id));
  const keep = def.edges.filter((e) => e.kind === "return" && def.nodes.some((n) => n.id === e.from) && def.nodes.some((n) => n.id === e.to));
  const chain: Edge[] = [];
  def.nodes.forEach((n, i) => {
    const next = def.nodes[i + 1];
    if (!next) return;
    const kind = chainKind(n);
    const old = def.edges.find((e) => e.from === n.id && e.to === next.id && e.kind === kind);
    const id = old?.id ?? uniqueId(`e-${n.id}-${next.id}`, [...taken, ...chain.map((c) => c.id)]);
    taken.add(id);
    chain.push({ id, from: n.id, to: next.id, kind });
  });
  return { ...def, edges: [...chain, ...keep] };
}

export function addStep(def: LoopDef, type: NodeType, at?: number): LoopDef {
  if (def.nodes.length >= MAX_NODES) return def;
  const node = newNode(def, type);
  const i = at === undefined ? def.nodes.length : Math.max(0, Math.min(at, def.nodes.length));
  const nodes = [...def.nodes.slice(0, i), node, ...def.nodes.slice(i)];
  return rebuildChain({ ...def, nodes });
}

export function removeStep(def: LoopDef, id: string): LoopDef {
  const nodes = def.nodes.filter((n) => n.id !== id);
  // a delivery that took its result from the removed step has nothing to offer: the field is emptied, validation says so
  const fixed = nodes.map((n) => (n.spec.type === "deliver" && n.spec.from === id ? { ...n, spec: { ...n.spec, from: "" } } : n));
  return rebuildChain({ ...def, nodes: fixed, edges: def.edges.filter((e) => e.from !== id && e.to !== id) });
}

export function moveStep(def: LoopDef, from: number, to: number): LoopDef {
  if (from === to || from < 0 || to < 0 || from >= def.nodes.length || to >= def.nodes.length) return def;
  const nodes = [...def.nodes];
  const [n] = nodes.splice(from, 1);
  nodes.splice(to, 0, n);
  return rebuildChain({ ...def, nodes });
}

export function patchNode(def: LoopDef, id: string, f: (n: Node) => Node): LoopDef {
  return { ...def, nodes: def.nodes.map((n) => (n.id === id ? f(n) : n)) };
}

export function patchSpec<T extends NodeSpec>(def: LoopDef, id: string, patch: Partial<T>): LoopDef {
  return patchNode(def, id, (n) => ({ ...n, spec: { ...n.spec, ...patch } as NodeSpec }));
}

// ---- return edges -----------------------------------------------------------------------------------------------------------

/** The step may send its result back: an agent or a script when it fails, a human gate when the person rejects. */
export const canReturn = (n: Node): boolean => n.spec.type === "agent" || n.spec.type === "script" || n.spec.type === "humanGate";

export const returnEdgeOf = (def: LoopDef, nodeId: string): Edge | undefined => def.edges.find((e) => e.kind === "return" && e.from === nodeId);

/** Sets (or clears, with `target` undefined) the one return edge of a step. */
export function setReturn(def: LoopDef, nodeId: string, target: string | undefined, maxAttempts = 2): LoopDef {
  const rest = def.edges.filter((e) => !(e.kind === "return" && e.from === nodeId));
  if (!target) return { ...def, edges: rest };
  const old = returnEdgeOf(def, nodeId);
  const id = old?.id ?? uniqueId(`r-${nodeId}`, def.edges.map((e) => e.id));
  return { ...def, edges: [...rest, { id, from: nodeId, to: target, kind: "return", maxAttempts: Math.max(1, Math.min(5, Math.round(maxAttempts))) }] };
}

/** Steps a return edge from `nodeId` may go back to: itself and every earlier step. */
export const returnTargets = (def: LoopDef, nodeId: string): Node[] => def.nodes.slice(0, def.nodes.findIndex((n) => n.id === nodeId) + 1);

/** How many times a step can run in one run: once, plus every round a return edge that restarts it may take. */
export function maxAttempts(def: LoopDef, nodeId: string): number {
  const i = def.nodes.findIndex((n) => n.id === nodeId);
  let rounds = 0;
  for (const e of def.edges) {
    if (e.kind !== "return") continue;
    const from = def.nodes.findIndex((n) => n.id === e.from);
    const to = def.nodes.findIndex((n) => n.id === e.to);
    if (to <= i && from >= i) rounds += e.maxAttempts ?? 1;
  }
  return 1 + rounds;
}

// ---- inputs and wording -----------------------------------------------------------------------------------------------------

export const nodeLabel = (n: Node): string => n.title.trim() || n.id;

/** `{{inputs.x}}` and `{{steps.y.summary}}` the person can insert from a list. */
export const variableChoices = (def: LoopDef, before: string): string[] => {
  const i = def.nodes.findIndex((n) => n.id === before);
  return [...def.inputs.map((x) => `{{inputs.${x.id}}}`), ...def.nodes.slice(0, Math.max(0, i)).filter((n) => n.spec.type === "agent" || n.spec.type === "script").map((n) => `{{steps.${n.id}.summary}}`)];
};

export const splitLines = (s: string): string[] => s.split("\n");
export const joinLines = (a: readonly string[]): string => a.join("\n");
export const csv = (a: readonly string[]): string => a.join(", ");
export const parseCsv = (s: string): string[] => s.split(",").map((x) => x.trim()).filter(Boolean);

/** A whole number from a text field, clamped; empty or not a number gives `fallback`. */
export function intField(s: string, min: number, max: number, fallback: number): number {
  const n = Math.round(Number(s.trim()));
  if (!s.trim() || !Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

// ---- the run view -----------------------------------------------------------------------------------------------------------

export type Pill = "waiting" | "running" | "approval" | "done" | "failed" | "skipped" | "ready";
export function pillOf(s: NodeStatus): Pill {
  switch (s) {
    case "idle":
      return "waiting";
    case "ready":
      return "ready";
    case "running":
      return "running";
    case "waitingGate":
    case "waitingDeliver":
      return "approval";
    case "succeeded":
      return "done";
    case "failed":
      return "failed";
    case "skipped":
      return "skipped";
  }
}

/** Steps of a stage that are finished (succeeded or skipped), over all steps: the run's progress. */
export function progress(def: LoopDef, state: RunState): { done: number; total: number; ratio: number } {
  const total = def.nodes.length;
  const done = def.nodes.filter((n) => ["succeeded", "skipped"].includes(state.nodes[n.id]?.status ?? "idle")).length;
  return { done, total, ratio: total === 0 ? 0 : done / total };
}

/** The stages to show: the engine's, or one stage per step in list order when the loop cannot be staged yet. */
export const stagesOf = (def: LoopDef, stages: Stage[] | null | undefined): Stage[] => (stages && stages.length ? stages : def.nodes.map((n, i) => ({ index: i, nodes: [n.id] })));

/** The step of a run that needs the person now: a gate waiting for an answer, or a delivery waiting for the click. */
export function waitingStep(def: LoopDef, state: RunState): string | undefined {
  return def.nodes.find((n) => state.nodes[n.id]?.status === "waitingGate" || state.nodes[n.id]?.status === "waitingDeliver")?.id;
}

/** The last human gate of the loop in list order: Deliver stays off until it was approved. */
export function lastGate(def: LoopDef): Node | undefined {
  return [...def.nodes].reverse().find((n) => n.spec.type === "humanGate");
}

/** Deliver is on only when a delivery waits and the last human gate says approved. Everything else is the engine's rule too. */
export function canDeliver(def: LoopDef, state: RunState): boolean {
  if (!state.pendingDeliver || state.delivering !== null) return false;
  if (state.status.state !== "running") return false;
  const gate = lastGate(def);
  return !gate || state.nodes[gate.id]?.lastOutcome === "approved";
}

export const isTerminal = (s: RunStatus): boolean => s.state === "done" || s.state === "failed" || s.state === "cancelled";

/** `1h 02m`, `4m 05s`, `12s`. */
export function duration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  if (m > 0) return `${m}m ${String(r).padStart(2, "0")}s`;
  return `${r}s`;
}

/** `842`, `12.4k`, `1.20M`. */
export function tokens(n: number): string {
  if (n < 1000) return String(Math.round(n));
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}k`;
  return `${(n / 1_000_000).toFixed(2)}M`;
}

export const versionName = (v: DeliverableMeta): string => `v${v.version}`;

/** The step state of a node, or an idle one (a run view can be drawn for a loop that has not reached a step). */
export const stateOf = (state: RunState, id: string): NodeState => state.nodes[id] ?? { status: "idle", attempts: 0, lastOutcome: null, versions: [], tokens: 0, durationMs: 0, feedback: null, error: null, note: null };

/** The return edge a step's latest restart came through, from the run's event list (`return:<edge>`); shown as "why it ran again". */
export function returnReason(state: RunState, id: string): { edge: string; from: string; text: string } | undefined {
  const fb = state.nodes[id]?.feedback;
  if (!fb) return undefined;
  const ev = [...state.events].reverse().find((e) => e.node === id && e.what.startsWith("return:"));
  return { edge: ev?.what.slice("return:".length) ?? "", from: fb.from, text: fb.text };
}

/** Whether `approval` is one the editor offers for a loop or a step (the review mode does not exist yet). */
export const offeredMode = (m: ApprovalMode | null | undefined): m is LoopMode => m === "readOnly" || m === "ask" || m === "edit" || m === "automatic";
