// What the canvas lets a person draw. These are the structural rules whose violation the backend reports as
// `edgeNotAllowed`, `duplicateOutcomeEdge`, `selfLoop`, `cycleWithoutReturn` and `returnNotBackEdge`; anything softer
// (a join with one input, a dead end, fan-out without a join) is allowed here and shown as a validation badge instead,
// because a graph is usually wrong for a while on its way to being right.
import type { Edge, EdgeKind, LoopDef, NodeSpec } from "../../../bindings/loops";
import { ancestors, descendants, indexOf, type Index } from "./model";

export type WhyNot = "unknownNode" | "fromDeliver" | "kindNotAllowed" | "selfLoop" | "duplicate" | "oncePerStep" | "wouldCycle" | "notBackEdge" | "none";

/** Kinds a step of this type may send (mirrors `source_allows` in validate.rs). */
export function kindsFor(spec: NodeSpec["type"]): EdgeKind[] {
  switch (spec) {
    case "agent":
    case "script":
    case "join":
      return ["success", "failure", "always", "return"];
    case "humanGate":
      return ["approved", "rejected", "return"];
    case "deliver":
      return [];
  }
}

const ONCE: ReadonlySet<EdgeKind> = new Set(["failure", "approved", "rejected", "return"]);

/** Why `kind` cannot be drawn from `from` to `to`, or "none" when it can. */
export function whyNot(def: LoopDef | Index, from: string, to: string, kind: EdgeKind, ignoreEdge?: string): WhyNot {
  const ix = "def" in def ? def : indexOf(def);
  const src = ix.nodes.get(from);
  if (!src || !ix.nodes.has(to)) return "unknownNode";
  if (src.spec.type === "deliver") return "fromDeliver";
  if (!kindsFor(src.spec.type).includes(kind)) return "kindNotAllowed";
  const others = ix.def.edges.filter((e) => e.id !== ignoreEdge);
  if (others.some((e) => e.from === from && e.to === to && e.kind === kind)) return "duplicate";
  if (ONCE.has(kind) && others.some((e) => e.from === from && e.kind === kind)) return "oncePerStep";
  if (kind === "return") {
    // A return goes to the step it leaves or to an earlier one: the target must reach the source through forward edges.
    if (from === to) return "none";
    return descendants(ix, to).has(from) ? "none" : "notBackEdge";
  }
  if (from === to) return "selfLoop";
  // A forward edge may not close a forward cycle: the target must not already lead to the source.
  if (descendants(ix, to).has(from)) return "wouldCycle";
  return "none";
}

export const canConnect = (def: LoopDef | Index, from: string, to: string, kind: EdgeKind): boolean => whyNot(def, from, to, kind) === "none";

/** The kinds that can be drawn between two steps, most natural first (the one a plain drag uses is the first). */
export function legalKinds(def: LoopDef | Index, from: string, to: string): EdgeKind[] {
  const ix = "def" in def ? def : indexOf(def);
  const src = ix.nodes.get(from);
  if (!src) return [];
  const order: EdgeKind[] = src.spec.type === "humanGate" ? ["approved", "rejected", "return"] : ["success", "failure", "always", "return"];
  return order.filter((k) => whyNot(ix, from, to, k) === "none");
}

/** Every step that has at least one legal kind towards it from `from`, in def order. */
export function legalTargets(def: LoopDef | Index, from: string): string[] {
  const ix = "def" in def ? def : indexOf(def);
  return ix.def.nodes.filter((n) => legalKinds(ix, from, n.id).length > 0).map((n) => n.id);
}

/** Whether the source can still send anything at all (a delivery cannot). */
export const canSend = (spec: NodeSpec["type"]): boolean => kindsFor(spec).length > 0;

/** True when `e` would still be legal if its kind were `kind` (inspector's kind selector). */
export function kindsForEdge(def: LoopDef, e: Edge): EdgeKind[] {
  const ix = indexOf(def);
  return kindsFor(ix.nodes.get(e.from)?.spec.type ?? "deliver").filter((k) => whyNot(ix, e.from, e.to, k, e.id) === "none");
}

export { ancestors };
