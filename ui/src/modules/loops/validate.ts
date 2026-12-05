// A small TypeScript twin of the engine's validation (`crates/loops/src/validate.rs`), used ONLY by the browser mock and the tests,
// so the editor can be shown and tested without the app. In the app `loops_validate` answers, with every rule. The issue codes,
// fields and node/edge ids are the engine's; the sentences are short English versions of the engine's.
import { ID_RE } from "./logic";
import type { Edge, EdgeKind, IssueView, LoopDef, Node, ReportView, Stage } from "./types";

const FORBIDDEN = new Set(["git", "gh", "hub", "env", "xargs", "sudo", "timeout", "find", "ssh", "nohup", "nice", "exec", "command"]);
const SHELLS = new Set(["sh", "bash", "zsh", "dash", "fish", "node", "python", "python3", "perl", "ruby"]);
const LEVEL = { readOnly: 0, ask: 1, edit: 2, automatic: 3, bypass: 4 } as const;
const ALLOWED_FROM: Record<string, EdgeKind[]> = {
  agent: ["success", "failure", "always", "return"],
  script: ["success", "failure", "always", "return"],
  humanGate: ["approved", "rejected", "always", "return"],
  join: ["success", "failure", "always"],
  deliver: [],
};

const base = (p: string): string => p.split(/[\\/]/).pop()!.toLowerCase().replace(/\.(exe|cmd|bat|com)$/, "");

function mk(code: string, fields: Record<string, unknown>, message: string, nodeIds: string[] = [], edgeIds: string[] = [], warning = false): IssueView {
  return { issue: { code, ...fields }, message, nodeIds, edgeIds, severity: warning ? "warning" : "error" };
}

/** Layers of the forward graph (the engine's stages), or null when it has a cycle. */
export function stagesOfDef(def: LoopDef): Stage[] | null {
  const fwd = def.edges.filter((e) => e.kind !== "return");
  const layer = new Map<string, number>();
  const indeg = new Map(def.nodes.map((n) => [n.id, 0]));
  for (const e of fwd) if (indeg.has(e.to) && indeg.has(e.from)) indeg.set(e.to, indeg.get(e.to)! + 1);
  const queue = def.nodes.filter((n) => indeg.get(n.id) === 0).map((n) => n.id);
  queue.forEach((id) => layer.set(id, 0));
  let seen = 0;
  while (queue.length) {
    const id = queue.shift()!;
    seen++;
    for (const e of fwd.filter((x) => x.from === id && indeg.has(x.to))) {
      layer.set(e.to, Math.max(layer.get(e.to) ?? 0, (layer.get(id) ?? 0) + 1));
      indeg.set(e.to, indeg.get(e.to)! - 1);
      if (indeg.get(e.to) === 0) queue.push(e.to);
    }
  }
  if (seen !== def.nodes.length) return null;
  const max = Math.max(-1, ...layer.values());
  return Array.from({ length: max + 1 }, (_, index) => ({ index, nodes: def.nodes.filter((n) => layer.get(n.id) === index).map((n) => n.id) }));
}

export function validateDef(def: LoopDef): ReportView {
  const errors: IssueView[] = [];
  const warnings: IssueView[] = [];
  const ids = new Set<string>();
  const out = (v: IssueView) => (v.severity === "error" ? errors : warnings).push(v);
  if (!ID_RE.test(def.id)) out(mk("badId", { kind: "loop", id: def.id }, `Loop id \`${def.id}\` must be 1 to 32 characters of a-z, 0-9 and -`));
  if (def.budget.maxTokens == null || def.budget.maxSeconds == null) out(mk("noRunBudget", {}, "A loop needs both a token cap and a time cap in `budget`"));
  if (LEVEL[def.approval] > LEVEL.automatic) out(mk("bypassNotAllowed", { node: null }, "A loop cannot use the Bypass mode"));
  for (const n of def.nodes) {
    if (!ID_RE.test(n.id)) out(mk("badId", { kind: "node", id: n.id }, `Step id \`${n.id}\` must be 1 to 32 characters of a-z, 0-9 and -`, [n.id]));
    if (ids.has(n.id)) out(mk("duplicateId", { kind: "node", id: n.id }, `Step id \`${n.id}\` is used twice`, [n.id]));
    ids.add(n.id);
  }
  const edgeIds = new Set<string>();
  for (const e of def.edges) {
    if (edgeIds.has(e.id)) out(mk("duplicateId", { kind: "edge", id: e.id }, `Edge id \`${e.id}\` is used twice`, [], [e.id]));
    edgeIds.add(e.id);
    for (const end of [e.from, e.to]) if (!ids.has(end)) out(mk("unknownEndpoint", { edge: e.id, node: end }, `Edge \`${e.id}\` points at \`${end}\`, which does not exist`, [], [e.id]));
  }
  const input = new Set(def.inputs.map((i) => i.id));
  const used = new Set<string>();
  const byId = new Map(def.nodes.map((n) => [n.id, n]));
  const idx = new Map(def.nodes.map((n, i) => [n.id, i]));
  for (const n of def.nodes) {
    const s = n.spec;
    if (s.type === "agent") {
      if (!s.prompt.trim()) out(mk("field", { node: n.id, field: "prompt", reason: "the prompt is empty" }, "prompt: the prompt is empty", [n.id]));
      if (s.approval && LEVEL[s.approval] > LEVEL[def.approval]) out(mk("approvalWidens", { node: n.id }, `\`${n.id}\` asks for a wider approval mode than its parent`, [n.id]));
      if (s.approval === "bypass") out(mk("bypassNotAllowed", { node: n.id }, "A loop cannot use the Bypass mode", [n.id]));
      if (!(s.timeoutSecs > 0)) out(mk("field", { node: n.id, field: "timeoutSecs", reason: "must be more than 0" }, "timeoutSecs: must be more than 0", [n.id]));
      for (const m of s.prompt.matchAll(/\{\{\s*([^}]*?)\s*\}\}/g)) refCheck(m[1], n, out, input, used, byId, idx);
    }
    if (s.type === "script") {
      const prog = s.argv[0] ?? "";
      if (!prog.trim()) out(mk("field", { node: n.id, field: "argv", reason: "name a program" }, "argv: name a program", [n.id]));
      else if (FORBIDDEN.has(base(prog))) out(mk("scriptProgramForbidden", { node: n.id, program: base(prog) }, `A script may not run \`${base(prog)}\`: it is git or a publisher, or a program that starts another program from its arguments`, [n.id]));
      else if (SHELLS.has(base(prog)) && (s.argv.includes("-c") || s.argv.includes("-e") || s.stdin)) out(mk("shellInline", { node: n.id }, `\`${n.id}\` runs a shell or interpreter on program text given inline or on standard input; name a program file instead`, [n.id]));
      for (const a of s.argv) if (a.includes("{{")) out(mk("placeholderNotAllowed", { node: n.id, field: "argv" }, "argv: variables are not allowed here", [n.id]));
      for (const b of s.env) {
        if (!/^LOOP_VAR_[A-Z0-9_]{1,50}$/.test(b.name)) out(mk("badEnvName", { node: n.id, name: b.name }, `Environment variable name \`${b.name}\` is not allowed`, [n.id]));
        for (const m of b.value.matchAll(/\{\{\s*([^}]*?)\s*\}\}/g)) refCheck(m[1], n, out, input, used, byId, idx);
      }
    }
    if (s.type === "deliver" && (!s.from || !byId.has(s.from))) out(mk("field", { node: n.id, field: "from", reason: "choose the step whose result is offered" }, "from: choose the step whose result is offered", [n.id]));
  }
  for (const i of def.inputs) if (!used.has(i.id)) out(mk("unusedInput", { input: i.id }, `The input \`${i.id}\` is never used`, [], [], true));
  // edges
  const fwd = def.edges.filter((e) => e.kind !== "return" && ids.has(e.from) && ids.has(e.to));
  for (const e of def.edges) {
    const from = byId.get(e.from);
    if (!from) continue;
    if (e.from === e.to) out(mk("selfLoop", { edge: e.id }, `Edge \`${e.id}\` leaves and enters the same step`, [e.from], [e.id]));
    if (!ALLOWED_FROM[from.spec.type].includes(e.kind)) out(mk("edgeNotAllowed", { edge: e.id, node: e.from, kind: e.kind, from_type: from.spec.type }, `Edge \`${e.id}\` of kind ${e.kind} cannot leave a ${from.spec.type} step (\`${e.from}\`)`, [e.from], [e.id]));
    if (e.kind === "return") {
      const a = e.maxAttempts;
      if (a == null || a < 1 || a > 5) out(mk("returnAttempts", { edge: e.id, found: a ?? null }, `Return edge \`${e.id}\` needs max attempts from 1 to 5`, [e.from], [e.id]));
      if (ids.has(e.to) && (idx.get(e.to) ?? 0) > (idx.get(e.from) ?? 0)) out(mk("returnNotBackEdge", { edge: e.id }, `Return edge \`${e.id}\` must go back to the step it leaves or to an earlier step`, [e.from, e.to], [e.id]));
    } else if (e.maxAttempts != null) out(mk("attemptsOnNonReturn", { edge: e.id }, `Edge \`${e.id}\` is not a return edge and has no attempts to set`, [], [e.id]));
  }
  for (const n of def.nodes) for (const kind of ["failure", "approved", "rejected", "return"] as const) {
    const same = def.edges.filter((e) => e.from === n.id && e.kind === kind);
    if (same.length > 1) out(mk("duplicateOutcomeEdge", { node: n.id, kind, edges: same.map((e) => e.id) }, `\`${n.id}\` has more than one ${kind} edge`, [n.id], same.map((e) => e.id)));
  }
  const stages = stagesOfDef(def);
  if (def.nodes.length > 0) {
    if (stages === null) {
      const cyc = def.nodes.map((n) => n.id);
      out(mk("cycleWithoutReturn", { nodes: cyc }, `These steps form a cycle with no return edge: ${cyc.join(", ")}`, cyc));
    } else {
      const starts = def.nodes.filter((n) => !fwd.some((e) => e.to === n.id));
      if (starts.length === 0) out(mk("noStart", {}, "The loop has no start (every step has an incoming edge)"));
      else if (starts.length > 1) out(mk("multipleStarts", { nodes: starts.map((n) => n.id) }, `The loop has more than one start: ${starts.map((n) => n.id).join(", ")}`, starts.map((n) => n.id)));
      const reach = new Set<string>(starts.slice(0, 1).map((n) => n.id));
      for (let changed = true; changed; ) {
        changed = false;
        for (const e of fwd) if (reach.has(e.from) && !reach.has(e.to)) reach.add(e.to), (changed = true);
      }
      for (const n of def.nodes) if (starts.length === 1 && !reach.has(n.id)) out(mk("unreachable", { node: n.id }, `\`${n.id}\` is never reached from the start`, [n.id]));
      for (const n of def.nodes) {
        const out_ = def.edges.filter((e) => e.from === n.id);
        const ends = n.spec.type === "humanGate" || n.spec.type === "deliver";
        if (!ends && !out_.some((e) => e.kind !== "return")) out(mk("deadEnd", { node: n.id }, `\`${n.id}\` has no way on: every path must end at a human gate or a delivery`, [n.id]));
      }
      // a delivery is reached only through a gate the person approved
      for (const n of def.nodes.filter((x) => x.spec.type === "deliver")) {
        const into = fwd.filter((e) => e.to === n.id);
        const viaGate = into.length > 0 && into.every((e) => e.kind === "approved" && byId.get(e.from)?.spec.type === "humanGate");
        if (!viaGate) out(mk("deliverNotAfterGate", { node: n.id }, `Delivery \`${n.id}\` can be reached without the person's approval at a human gate`, [n.id], into.map((e) => e.id)));
      }
    }
  }
  return { errors, warnings, ok: errors.length === 0, stages };
}

function refCheck(ref: string, n: Node, out: (v: IssueView) => void, input: Set<string>, used: Set<string>, byId: Map<string, Node>, idx: Map<string, number>): void {
  const a = /^inputs\.([a-z0-9-]{1,32})$/.exec(ref);
  const b = /^steps\.([a-z0-9-]{1,32})\.summary$/.exec(ref);
  if (a) {
    used.add(a[1]);
    if (!input.has(a[1])) out(mk("unknownInput", { node: n.id, name: a[1] }, `\`${n.id}\` uses the input \`${a[1]}\`, which the loop does not declare`, [n.id]));
  } else if (b) {
    const t = byId.get(b[1]);
    if (!t || !(t.spec.type === "agent" || t.spec.type === "script")) out(mk("unknownStep", { node: n.id, step: b[1] }, `\`${n.id}\` names the step \`${b[1]}\`, which is not an agent or script step of this loop`, [n.id]));
    else if ((idx.get(b[1]) ?? 0) >= (idx.get(n.id) ?? 0)) out(mk("stepNotUpstream", { node: n.id, step: b[1] }, `\`${n.id}\` names the step \`${b[1]}\`, which does not run before it`, [n.id]));
  } else out(mk("badPlaceholder", { node: n.id, field: "prompt", reason: `\`{{${ref}}}\` is not a variable` }, `\`{{${ref}}}\` is not a variable`, [n.id]));
}

export const edgeOfDef = (def: LoopDef, id: string): Edge | undefined => def.edges.find((e) => e.id === id);
