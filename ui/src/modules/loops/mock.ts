// The in-memory Loops backend of a plain browser (`?scenario=` pages, screenshots) and of the tests. It follows the engine's rules
// closely enough to show every screen: runs wait at gates, a rejection goes back, a delivery needs the plan and a click. It is a demo
// double, not the engine: in the app the Rust side (`loops_*`) answers.
import { TEMPLATES } from "./templates";
import { stagesOfDef, validateDef } from "./validate";
import type { ApprovalMode, DeliverPlan, DeliveryResult, DeliverableMeta, GateItem, InboxItem, LibraryList, LoopDef, NodeState, ReviewFlag, ReviewView, RunRow, RunState, RunView, ScriptTrustItem } from "./types";
import type { LoopsApi } from "./api";

export type LoopsScenario = "empty" | "demo";

const NOW = Date.UTC(2026, 11, 4, 9, 30, 0);
const MIN = 60_000;

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

function node(over: Partial<NodeState> = {}): NodeState {
  return { status: "idle", attempts: 0, lastOutcome: null, versions: [], tokens: 0, durationMs: 0, feedback: null, error: null, note: null, ...over };
}
function version(n: number, summary: string, at: number): DeliverableMeta {
  return { version: n, hash: `${n}`.repeat(64).slice(0, 64), bytes: summary.length, summary, createdMs: at };
}

const TEXTS: Record<string, string> = {
  "build/1": "Added the retry helper in src/net/retry.ts and used it in the fetch client.\n\nFiles: src/net/retry.ts, src/net/client.ts\nOpen question: the backoff cap is 30 s.\n",
  "build/2": "Added the retry helper in src/net/retry.ts and used it in the fetch client.\n\nFiles: src/net/retry.ts, src/net/client.ts, tests/retry.test.ts\nThe backoff cap is 30 s and is covered by a test.\n",
  "tests/1": "FAIL tests/retry.test.ts\n  retries three times\n    expected 3 calls, received 2\n",
  "tests/2": "ok  tests/retry.test.ts (4 tests)\nok  tests/client.test.ts (12 tests)\n",
  "review/1": "Looks correct. One nit: name the constant MAX_BACKOFF_MS.\n",
};

function def(id: string): LoopDef {
  return clone(TEMPLATES.find((t) => t.id === id)!);
}

function baseState(d: LoopDef, runId: string, started: number, nodes: Record<string, NodeState>, status: RunState["status"], extra: Partial<RunState> = {}): RunState {
  return {
    schema: 1,
    runId,
    loopId: d.id,
    inputs: { task: "Add a retry helper with exponential backoff to the fetch client" },
    userMode: "automatic",
    runMode: "edit",
    status,
    budget: { maxTokens: d.budget.maxTokens, maxSeconds: d.budget.maxSeconds },
    tokensUsed: Object.values(nodes).reduce((a, n) => a + n.tokens, 0),
    elapsedMs: Object.values(nodes).reduce((a, n) => a + n.durationMs, 0),
    startedMs: started,
    updatedMs: started + 20 * MIN,
    nodes: Object.fromEntries(d.nodes.map((n) => [n.id, nodes[n.id] ?? node()])),
    edges: {},
    returns: {},
    pendingDeliver: null,
    delivering: null,
    events: [],
    ...extra,
  };
}

interface Run {
  state: RunState;
  def: LoopDef;
  repoId: string;
  delivery: DeliveryResult | null;
  error: string | null;
}

export interface MockOptions {
  /** Files `deliverPlan` reports. */
  files?: DeliverPlan["files"];
  /** The default branch of the fake remote (a delivery to it needs the extra confirmation). */
  defaultBranch?: string;
}

export function createMockLoops(scenario: LoopsScenario = "demo", opts: MockOptions = {}): LoopsApi & { _runs: Map<string, Run>; _tick(runId: string): void } {
  const saved = new Map<string, LoopDef>();
  const runs = new Map<string, Run>();
  const listeners = new Set<(runId: string) => void>();
  const trusted = new Set<string>();
  let userMode: ApprovalMode = "automatic";
  let counter = 0;
  const emit = (id: string) => listeners.forEach((l) => l(id));

  const files = opts.files ?? [
    { path: "src/net/retry.ts", status: "A" as const },
    { path: "src/net/client.ts", status: "M" as const },
    { path: "tests/retry.test.ts", status: "A" as const },
  ];
  const defaultBranch = opts.defaultBranch ?? "main";

  function seed(): void {
    const t0 = NOW - 3 * 60 * MIN;
    // 1. running: the tests failed once, so build ran again (v2) and the tests run now (attempt 2 of 4)
    const d1 = def("build-and-review");
    d1.id = "build-and-review";
    saved.set(d1.id, clone(d1));
    const s1 = baseState(
      d1,
      "r-retry-helper",
      t0,
      {
        build: node({ status: "succeeded", attempts: 2, lastOutcome: "success", tokens: 84_200, durationMs: 11 * MIN, versions: [version(1, TEXTS["build/1"].slice(0, 90), t0 + 5 * MIN), version(2, TEXTS["build/2"].slice(0, 90), t0 + 19 * MIN)], feedback: { from: "tests", text: TEXTS["tests/1"] } }),
        tests: node({ status: "running", attempts: 2, lastOutcome: "failure", durationMs: 2 * MIN, versions: [version(1, "1 test failed", t0 + 7 * MIN)] }),
      },
      { state: "running" },
      { returns: { r1: 1 }, events: [{ seq: 1, atMs: t0 + 19 * MIN, node: "build", what: "return:r1" }] },
    );
    runs.set(s1.runId, { state: s1, def: d1, repoId: "backend", delivery: null, error: null });
    // 2. waiting at the human gate
    const d2 = def("build-and-review");
    const s2 = baseState(d2, "r-pagination", t0 - 90 * MIN, {
      build: node({ status: "succeeded", attempts: 1, lastOutcome: "success", tokens: 61_000, durationMs: 9 * MIN, versions: [version(1, "Added cursor pagination to the orders list.", t0 - 80 * MIN)] }),
      tests: node({ status: "succeeded", attempts: 1, lastOutcome: "success", durationMs: 3 * MIN, versions: [version(1, "ok 31 tests", t0 - 75 * MIN)] }),
      review: node({ status: "succeeded", attempts: 1, lastOutcome: "success", tokens: 22_500, durationMs: 4 * MIN, versions: [version(1, TEXTS["review/1"], t0 - 70 * MIN)] }),
      signoff: node({ status: "waitingGate" }),
    }, { state: "running" });
    runs.set(s2.runId, { state: s2, def: d2, repoId: "backend", delivery: null, error: null });
    // 3. waiting for the click on Deliver (the gate was approved)
    const d3 = def("docs-update");
    const gate3 = d3.nodes.find((n) => n.spec.type === "humanGate")!.id;
    const deliver3 = d3.nodes.find((n) => n.spec.type === "deliver")!;
    const nodes3: Record<string, NodeState> = {};
    for (const n of d3.nodes) nodes3[n.id] = node({ status: "succeeded", attempts: 1, lastOutcome: n.id === gate3 ? "approved" : "success", tokens: n.spec.type === "agent" ? 30_000 : 0, durationMs: 5 * MIN, versions: n.spec.type === "agent" || n.spec.type === "script" ? [version(1, "Updated docs/loops.md and the README table.", t0 - 30 * MIN)] : [] });
    nodes3[deliver3.id] = node({ status: "waitingDeliver" });
    const fromStep = deliver3.spec.type === "deliver" ? deliver3.spec.from : "";
    const s3 = baseState(d3, "r-docs-refresh", t0 - 60 * MIN, nodes3, { state: "running" }, { inputs: { topic: "The Loops page" }, pendingDeliver: { requestId: "dq1", runId: "r-docs-refresh", nodeId: deliver3.id, title: "Refresh the Loops documentation", fromStep, version: 1, contentHash: "a".repeat(64), summary: "Updated docs/loops.md and the README table.", createdMs: t0 - 5 * MIN } });
    runs.set(s3.runId, { state: s3, def: d3, repoId: "backend", delivery: null, error: null });
    // history
    const d4 = def("bugfix-with-repro");
    const s4 = baseState(d4, "r-null-total", t0 - 2000 * MIN, Object.fromEntries(d4.nodes.map((n) => [n.id, node({ status: "succeeded", attempts: 1, lastOutcome: n.spec.type === "humanGate" ? "approved" : "success", tokens: n.spec.type === "agent" ? 52_000 : 0, durationMs: 6 * MIN })])), { state: "done" });
    runs.set(s4.runId, { state: s4, def: d4, repoId: "backend", delivery: { branch: "loop/r-null-total", commit: "9f3c2ab41d7e", remoteUrl: "https://github.com/ferencfarkas09/IntelyIDE.git", compareUrl: "https://github.com/ferencfarkas09/IntelyIDE/compare/main...loop/r-null-total?expand=1" }, error: null });
    const s5 = baseState(d1, "r-flaky-spike", t0 - 3000 * MIN, { build: node({ status: "failed", attempts: 1, lastOutcome: "failure", tokens: 310_000, durationMs: 21 * MIN, error: "the step used more tokens than its budget" }) }, { state: "failed", node: "build", reason: "budgetTokens" });
    runs.set(s5.runId, { state: s5, def: d1, repoId: "admin", delivery: null, error: null });
    const s6 = baseState(d3, "r-readme-pass", t0 - 4000 * MIN, {}, { state: "cancelled" });
    runs.set(s6.runId, { state: s6, def: d3, repoId: "admin", delivery: null, error: null });
  }
  if (scenario === "demo") seed();

  const gateItem = (r: Run, nodeId: string): GateItem => {
    const n = r.def.nodes.find((x) => x.id === nodeId)!;
    const steps = r.def.nodes.filter((x) => (x.spec.type === "agent" || x.spec.type === "script") && r.state.nodes[x.id]?.versions.length).map((x) => {
      const v = r.state.nodes[x.id].versions.at(-1)!;
      return { nodeId: x.id, version: v.version, hash: v.hash, summary: v.summary };
    });
    return { kind: "gate", requestId: `g-${r.state.runId}-${nodeId}`, runId: r.state.runId, nodeId, message: n.spec.type === "humanGate" ? n.spec.message : "", steps };
  };
  const inbox = (): InboxItem[] => {
    const out: InboxItem[] = [];
    for (const r of runs.values()) {
      if (r.state.status.state !== "running" && r.state.status.state !== "paused") continue;
      for (const n of r.def.nodes) if (r.state.nodes[n.id]?.status === "waitingGate") out.push(gateItem(r, n.id));
    }
    return out;
  };
  const get = (id: string): Run => {
    const r = runs.get(id);
    if (!r) throw { code: "notFound", message: `not found: ${id}` };
    return r;
  };
  const view = (r: Run): RunView => ({ state: clone(r.state), def: clone(r.def), meta: { repoId: r.repoId, repoPath: `/demo/${r.repoId}`, loopId: r.def.id, name: r.def.name }, driving: r.state.status.state === "running", error: r.error, delivery: r.delivery, needsYou: inbox().filter((i) => i.runId === r.state.runId) });
  const touch = (r: Run) => ((r.state.updatedMs += 1000), emit(r.state.runId));

  /** Lets the run take its next step (demo autoplay and tests): the running step ends, the next one starts or a gate opens. */
  function tick(runId: string): void {
    const r = get(runId);
    if (r.state.status.state !== "running") return;
    const d = r.def;
    const cur = d.nodes.find((n) => r.state.nodes[n.id].status === "running" || r.state.nodes[n.id].status === "ready");
    if (!cur) return;
    const ns = r.state.nodes[cur.id];
    ns.status = "succeeded";
    ns.lastOutcome = "success";
    ns.attempts = Math.max(1, ns.attempts);
    if (cur.spec.type === "agent" || cur.spec.type === "script") {
      const n = ns.versions.length + 1;
      ns.versions.push(version(n, TEXTS[`${cur.id}/${n}`] ?? `${cur.title || cur.id} finished.`, r.state.updatedMs));
      ns.tokens += cur.spec.type === "agent" ? 18_000 : 0;
      r.state.tokensUsed += cur.spec.type === "agent" ? 18_000 : 0;
    }
    const next = d.nodes[d.nodes.findIndex((n) => n.id === cur.id) + 1];
    if (next) openStep(r, next.id);
    touch(r);
  }
  function openStep(r: Run, id: string): void {
    const n = r.def.nodes.find((x) => x.id === id)!;
    const s = r.state.nodes[id];
    if (n.spec.type === "humanGate") s.status = "waitingGate";
    else if (n.spec.type === "deliver") {
      s.status = "waitingDeliver";
      const from = n.spec.from;
      const v = r.state.nodes[from]?.versions.at(-1);
      r.state.pendingDeliver = { requestId: `dq-${r.state.runId}`, runId: r.state.runId, nodeId: id, title: n.spec.title, fromStep: from, version: v?.version ?? 1, contentHash: v?.hash ?? "a".repeat(64), summary: v?.summary ?? "", createdMs: r.state.updatedMs };
    } else {
      s.status = "running";
      s.attempts += 1;
    }
  }

  function planOf(r: Run, target?: string): DeliverPlan {
    const t = target?.trim() || `loop/${r.state.runId}`;
    return {
      repoId: r.repoId,
      remote: "origin",
      remoteUrl: "https://github.com/ferencfarkas09/IntelyIDE.git",
      sourceBranch: `loop/${r.state.runId}`,
      targetBranch: t,
      currentBranch: "feature/orders",
      defaultBranch,
      needsProtectedConfirm: t === defaultBranch || t === "master" || t.startsWith("release/"),
      message: `${r.state.pendingDeliver?.title ?? "Loop result"}\n\nDelivered from a loop run (${r.def.id}, run ${r.state.runId}).`,
      files: files.map((f) => ({ ...f })),
      blocked: [".env.local"],
      diffstat: { files: files.length, insertions: 142, deletions: 7 },
      planHash: `plan-${r.state.runId}-${t}-${files.length}`,
    };
  }

  const api: LoopsApi & { _runs: Map<string, Run>; _tick(runId: string): void } = {
    _runs: runs,
    _tick: tick,
    templates: async () => clone(TEMPLATES),
    list: async (): Promise<LibraryList> => ({ loops: [...saved.values()].map((d) => ({ id: d.id, name: d.name, description: d.description, nodes: d.nodes.length })), broken: [] }),
    load: async (id) => {
      const d = saved.get(id);
      if (!d) throw { code: "loopsStorage", message: `not found: ${id}` };
      return clone(d);
    },
    validate: async (d) => validateDef(d),
    save: async (d, overwrite) => {
      const r = validateDef(d);
      if (!r.ok) throw { code: "loopInvalid", message: "the loop is not valid" };
      if (saved.has(d.id) && !overwrite) throw { code: "loopExists", message: "a loop with this id already exists" };
      saved.set(d.id, clone(d));
    },
    remove: async (id) => void saved.delete(id),
    importReview: async (text): Promise<ReviewView> => {
      let parsed: LoopDef;
      try {
        parsed = JSON.parse(text) as LoopDef;
        if (typeof parsed !== "object" || parsed === null || !Array.isArray(parsed.nodes)) throw new Error("not a loop file");
      } catch (e) {
        return { parseError: e instanceof Error ? e.message : String(e), report: { errors: [], warnings: [], ok: false, stages: null }, summary: null, def: null, canSave: false };
      }
      const report = validateDef(parsed);
      const agents = parsed.nodes.flatMap((n) => (n.spec.type === "agent" ? [{ node: n.id, role: n.spec.role, provider: n.spec.provider, model: n.spec.model, place: n.spec.place, approval: (n.spec.approval ?? parsed.approval) as ApprovalMode, tokenBudget: n.spec.tokenBudget, timeoutSecs: n.spec.timeoutSecs }] : []));
      const scripts = parsed.nodes.flatMap((n) => (n.spec.type === "script" ? [{ node: n.id, program: n.spec.argv[0] ?? "", argv: n.spec.argv, timeoutSecs: n.spec.timeoutSecs }] : []));
      const flags: ReviewFlag[] = [];
      if (scripts.length) flags.push({ flag: "runsScripts", nodes: scripts.map((s) => s.node) });
      const auto = agents.filter((a) => a.approval === "automatic").map((a) => a.node);
      if (auto.length) flags.push({ flag: "automaticApproval", nodes: auto });
      return {
        parseError: null,
        report,
        def: parsed,
        canSave: report.ok,
        summary: { id: parsed.id, name: parsed.name, description: parsed.description, approval: parsed.approval, budget: parsed.budget, agents, scripts, gates: parsed.nodes.filter((n) => n.spec.type === "humanGate").length, joins: parsed.nodes.filter((n) => n.spec.type === "join").length, delivers: parsed.nodes.filter((n) => n.spec.type === "deliver").length, inputs: parsed.inputs.map((i) => i.id), maxReturns: parsed.edges.reduce((a, e) => a + (e.kind === "return" ? (e.maxAttempts ?? 0) : 0), 0), stages: stagesOfDef(parsed) ?? [], flags: flags },
      };
    },
    needsTrust: async (d): Promise<ScriptTrustItem[]> =>
      d.nodes.flatMap((n) => {
        if (n.spec.type !== "script") return [];
        const hash = `${d.id}/${n.id}/${n.spec.argv.join(" ")}/${n.spec.timeoutSecs}`;
        return trusted.has(hash) ? [] : [{ nodeId: n.id, argv: n.spec.argv, stdin: n.spec.stdin ?? null, envNames: n.spec.env.map((e) => e.name), timeoutSecs: n.spec.timeoutSecs, hash, firstTime: true }];
      }),
    userMode: async () => userMode,
    start: async (d, inputs, repoId, confirmed) => {
      const need = await api.needsTrust(d);
      for (const [, h] of confirmed) trusted.add(h);
      const still = need.filter((x) => !confirmed.some(([, h]) => h === x.hash));
      if (still.length) throw { code: "needsTrust", message: "scripts need to be trusted first", detail: JSON.stringify(still) };
      const r = validateDef(d);
      if (!r.ok) throw { code: "loopsEngine", message: "the loop is not valid" };
      const id = `r-${(++counter).toString(36).padStart(4, "0")}`;
      const state = baseState(d, id, NOW, {}, { state: "running" }, { inputs, userMode, runMode: userMode });
      runs.set(id, { state, def: clone(d), repoId, delivery: null, error: null });
      openStep(runs.get(id)!, d.nodes[0].id);
      emit(id);
      return id;
    },
    runs: async (): Promise<RunRow[]> =>
      [...runs.values()].map((r) => ({ runId: r.state.runId, loopId: r.def.id, name: r.def.name, repoId: r.repoId, status: r.state.status, startedMs: r.state.startedMs, updatedMs: r.state.updatedMs, tokensUsed: r.state.tokensUsed, elapsedMs: r.state.elapsedMs, driving: r.state.status.state === "running" })).sort((a, b) => b.startedMs - a.startedMs),
    run: async (id) => view(get(id)),
    deliverable: async (runId, step, v) => {
      const r = get(runId);
      const meta = r.state.nodes[step]?.versions.find((x) => x.version === v);
      if (!meta) throw { code: "notFound", message: `not found: ${step} v${v}` };
      return TEXTS[`${step}/${v}`] ?? meta.summary;
    },
    inbox: async () => inbox(),
    pause: async (id) => {
      const r = get(id);
      if (r.state.status.state !== "running") throw { code: "invalid", message: "cannot pause a run that is not running" };
      r.state.status = { state: "paused" };
      touch(r);
    },
    resume: async (id) => {
      const r = get(id);
      if (r.state.status.state === "paused") r.state.status = { state: "running" };
      touch(r);
    },
    cancel: async (id) => {
      const r = get(id);
      r.state.status = { state: "cancelled" };
      r.state.pendingDeliver = null;
      for (const n of Object.values(r.state.nodes)) if (["running", "ready", "waitingGate", "waitingDeliver"].includes(n.status)) n.status = "idle";
      touch(r);
    },
    rerunFrom: async (id, nodeId) => {
      const r = get(id);
      const i = r.def.nodes.findIndex((n) => n.id === nodeId);
      if (i < 0) throw { code: "loopsEngine", message: `no step \`${nodeId}\` in this loop` };
      r.def.nodes.slice(i).forEach((n) => {
        const s = r.state.nodes[n.id];
        s.status = "idle";
        s.lastOutcome = null;
        s.error = null;
      });
      r.state.pendingDeliver = null;
      if (r.state.status.state !== "paused") r.state.status = { state: "running" };
      openStep(r, nodeId);
      touch(r);
    },
    answerGate: async (requestId, approve, note) => {
      const item = inbox().find((i): i is GateItem => i.kind === "gate" && i.requestId === requestId);
      if (!item) throw { code: "notFound", message: "no such question is waiting" };
      const r = get(item.runId);
      const s = r.state.nodes[item.nodeId];
      s.note = note ?? null;
      if (approve) {
        s.status = "succeeded";
        s.lastOutcome = "approved";
        s.attempts += 1;
        const next = r.def.nodes[r.def.nodes.findIndex((n) => n.id === item.nodeId) + 1];
        if (next) openStep(r, next.id);
      } else {
        s.status = "failed";
        s.lastOutcome = "rejected";
        s.attempts += 1;
        const ret = r.def.edges.find((e) => e.kind === "return" && e.from === item.nodeId);
        if (ret) {
          const i = r.def.nodes.findIndex((n) => n.id === ret.to);
          r.def.nodes.slice(i).forEach((n) => (r.state.nodes[n.id].status = "idle"));
          r.state.nodes[ret.to].feedback = { from: item.nodeId, text: note ?? "The reviewer rejected the result without a note." };
          r.state.returns[ret.id] = (r.state.returns[ret.id] ?? 0) + 1;
          r.state.events.push({ seq: r.state.events.length + 1, atMs: r.state.updatedMs, node: ret.to, what: `return:${ret.id}` });
          openStep(r, ret.to);
        } else r.state.status = { state: "failed", node: item.nodeId, reason: "rejected" };
      }
      touch(r);
    },
    answerScript: async () => undefined,
    deliverPlan: async (id, target) => {
      const r = get(id);
      if (!r.state.pendingDeliver) throw { code: "invalid", message: "no delivery is waiting" };
      return planOf(r, target);
    },
    deliver: async (id, planHash, target, confirmProtected) => {
      const r = get(id);
      const p = planOf(r, target);
      if (p.planHash !== planHash) throw { code: "deliverPlanChanged", message: "the files or the target changed since the confirmation was shown" };
      if (p.needsProtectedConfirm && confirmProtected !== p.targetBranch) throw { code: "deliverRefused", message: `'${p.targetBranch}' is a live branch: type its exact name to confirm the push` };
      r.state.pendingDeliver = null;
      const nodeId = r.def.nodes.find((n) => r.state.nodes[n.id].status === "waitingDeliver")!.id;
      r.state.nodes[nodeId].status = "succeeded";
      r.state.nodes[nodeId].lastOutcome = "success";
      r.state.status = { state: "done" };
      r.delivery = { branch: p.targetBranch, commit: "c0ffee1234ab", remoteUrl: p.remoteUrl, compareUrl: `https://github.com/ferencfarkas09/IntelyIDE/compare/${defaultBranch}...${p.targetBranch}?expand=1` };
      touch(r);
      return r.delivery;
    },
    resolveDelivery: async () => undefined,
    onChanged: (cb) => {
      listeners.add(cb);
      return () => void listeners.delete(cb);
    },
  };
  return api;
}
