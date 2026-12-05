// Run mode: turns a RunState (bindings) into what the canvas draws on top of the graph. Read-only; nothing here touches
// the loop or the run.
import type { LoopDef, NodeStatus, RunState, RunStatus } from "../../../bindings/loops";
import { indexOf, returnBody, stagesOf, type StageView } from "./model";

export type RunDisplay = "pending" | "running" | "waiting" | "done" | "failed" | "skipped";

export interface NodeOverlay {
  display: RunDisplay;
  status: NodeStatus;
  /** Starts so far (0 when never run). */
  attempt: number;
  /** Starts a return edge allows: 1 plus the largest budget of any return loop containing this step. */
  maxAttempts: number;
  tokens: number | null;
  durationMs: number | null;
  /** Deliverable version numbers, oldest first. */
  versions: number[];
  error: string | null;
  note: string | null;
}
export interface EdgeOverlay {
  /** How often a return edge was taken. */
  taken: number;
  max: number;
  state: "arrived" | "dead" | "idle";
}
export interface RunOverlay {
  nodes: Map<string, NodeOverlay>;
  edges: Map<string, EdgeOverlay>;
  stages: StageView[];
  /** Steps finished (or skipped) out of all steps. */
  progress: { done: number; total: number };
  tokens: { used: number; max: number | null };
  elapsedMs: { used: number; max: number | null };
  status: RunStatus;
}

export const displayOf = (s: NodeStatus): RunDisplay =>
  s === "running" ? "running" : s === "waitingGate" || s === "waitingDeliver" ? "waiting" : s === "succeeded" ? "done" : s === "failed" ? "failed" : s === "skipped" ? "skipped" : "pending";

export function buildOverlay(def: LoopDef, run: RunState): RunOverlay {
  const ix = indexOf(def);
  const maxFor = new Map<string, number>();
  for (const e of def.edges) {
    if (e.kind !== "return" || !ix.nodes.has(e.from) || !ix.nodes.has(e.to)) continue;
    for (const id of returnBody(ix, e)) maxFor.set(id, Math.max(maxFor.get(id) ?? 0, e.maxAttempts ?? 0));
  }
  const nodes = new Map<string, NodeOverlay>();
  let done = 0;
  for (const n of def.nodes) {
    const s = run.nodes[n.id];
    const display = s ? displayOf(s.status) : "pending";
    if (display === "done" || display === "skipped") done++;
    const attempt = s?.attempts ?? 0;
    nodes.set(n.id, {
      display,
      status: s?.status ?? "idle",
      attempt,
      maxAttempts: Math.max(attempt, 1 + (maxFor.get(n.id) ?? 0)),
      tokens: s?.tokens ?? null,
      durationMs: s?.durationMs ?? null,
      versions: (s?.versions ?? []).map((v) => v.version),
      error: s?.error ?? null,
      note: s?.note ?? null,
    });
  }
  const edges = new Map<string, EdgeOverlay>();
  for (const e of def.edges) {
    edges.set(e.id, e.kind === "return" ? { taken: run.returns[e.id] ?? 0, max: e.maxAttempts ?? 0, state: "idle" } : { taken: 0, max: 0, state: run.edges[e.id] ?? "idle" });
  }
  return {
    nodes,
    edges,
    stages: stagesOf(ix),
    progress: { done, total: def.nodes.length },
    tokens: { used: run.tokensUsed ?? 0, max: run.budget.maxTokens ?? null },
    elapsedMs: { used: run.elapsedMs ?? 0, max: run.budget.maxSeconds != null ? run.budget.maxSeconds * 1000 : null },
    status: run.status,
  };
}

/** "1.2k", "18.2k", "2.4M". */
export function compactNumber(n: number): string {
  if (n < 1000) return String(Math.round(n));
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : n < 100_000 ? 1 : 0).replace(/\.0$/, "")}k`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
}

/** "41s", "2m 14s", "1h 05m". */
export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
