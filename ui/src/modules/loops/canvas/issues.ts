// Validation issues from crates/loops, indexed by the node or edge they are about (the Rust `node_ids()` / `edge_ids()`
// are not exported to TypeScript, so the same mapping lives here and is tested against every issue code).
import type { Issue, Report } from "../../../bindings/loops";
import { t, type MessageKey } from "../../../i18n";

export type Severity = "error" | "warning";
export interface Flag {
  severity: Severity;
  issue: Issue;
}
export interface IssueMap {
  byNode: Map<string, Flag[]>;
  byEdge: Map<string, Flag[]>;
  /** Issues about the loop as a whole (no start, no budget, an unused input...). */
  global: Flag[];
  errors: number;
  warnings: number;
}

/** The steps and edges an issue is about. */
export function issueTargets(i: Issue): { nodes: string[]; edges: string[] } {
  const n = (...ids: (string | null | undefined)[]) => ids.filter((x): x is string => typeof x === "string");
  switch (i.code) {
    case "multipleStarts":
    case "cycleWithoutReturn":
      return { nodes: i.nodes, edges: [] };
    case "unknownEndpoint":
      return { nodes: n(i.node), edges: [i.edge] };
    case "edgeNotAllowed":
      return { nodes: [i.node], edges: [i.edge] };
    case "duplicateOutcomeEdge":
      return { nodes: [i.node], edges: i.edges };
    case "selfLoop":
    case "returnAttempts":
    case "attemptsOnNonReturn":
    case "returnNotBackEdge":
    case "returnCrossesParallel":
      return { nodes: [], edges: [i.edge] };
    case "unreachable":
    case "deadEnd":
    case "deliverNotAfterGate":
    case "fanOutNotJoined":
    case "implicitJoin":
    case "joinTooFewInputs":
    case "orphanJoin":
    case "badPlaceholder":
    case "unknownInput":
    case "unknownStep":
    case "stepNotUpstream":
    case "placeholderNotAllowed":
    case "badEnvName":
    case "scriptProgramForbidden":
    case "approvalWidens":
    case "badPath":
    case "shellInline":
    case "tooLong":
      return { nodes: [i.node], edges: [] };
    case "field":
    case "bypassNotAllowed":
      return { nodes: n(i.node), edges: [] };
    case "parallelWriteOverlap":
      return { nodes: [i.a, i.b], edges: [] };
    case "badId":
    case "duplicateId":
      return i.kind === "node" ? { nodes: [i.id], edges: [] } : i.kind === "edge" ? { nodes: [], edges: [i.id] } : { nodes: [], edges: [] };
    default:
      return { nodes: [], edges: [] };
  }
}

export function buildIssueMap(report: Report | null | undefined): IssueMap {
  const m: IssueMap = { byNode: new Map(), byEdge: new Map(), global: [], errors: 0, warnings: 0 };
  if (!report) return m;
  const add = (issue: Issue, severity: Severity) => {
    const flag: Flag = { severity, issue };
    const { nodes, edges } = issueTargets(issue);
    if (severity === "error") m.errors++;
    else m.warnings++;
    if (!nodes.length && !edges.length) m.global.push(flag);
    for (const id of nodes) (m.byNode.get(id) ?? m.byNode.set(id, []).get(id)!).push(flag);
    for (const id of edges) (m.byEdge.get(id) ?? m.byEdge.set(id, []).get(id)!).push(flag);
  };
  for (const e of report.errors) add(e, "error");
  for (const w of report.warnings) add(w, "warning");
  return m;
}

/** The worst severity among flags, or `null` for none. */
export const worst = (flags: readonly Flag[] | undefined): Severity | null => (!flags?.length ? null : flags.some((f) => f.severity === "error") ? "error" : "warning");

/** A human sentence for an issue. `titleOf` turns a step id into its title. */
export function issueText(i: Issue, titleOf: (id: string) => string): string {
  const params: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(i)) {
    if (k === "code") continue;
    if (Array.isArray(v)) params[k] = v.map((x) => (typeof x === "string" ? titleOf(x) : String(x))).join(", ");
    else if (typeof v === "string" && ["node", "step", "a", "b"].includes(k)) params[k] = titleOf(v);
    else params[k] = v ?? "";
  }
  return t(`loops.canvas.issue.${i.code}` as MessageKey, params);
}
