// Demo loops for tests, the screenshot scenario and the design preview. Example data only; nothing here is a real project.
import type { AgentSpec, Edge, EdgeKind, LoopDef, Node, NodeState, Report, RunState } from "../../../bindings/loops";

const agent = (id: string, title: string, role: string, model: string, extra: Partial<AgentSpec> = {}, provider = "claude"): Node => ({
  id,
  title,
  spec: { type: "agent", prompt: `${title}: {{inputs.task}}`, role, provider, model, place: { kind: "local" }, timeoutSecs: 900, tokenBudget: 200000, ...extra },
});
const script = (id: string, title: string, argv: string[]): Node => ({ id, title, spec: { type: "script", argv, timeoutSecs: 600 } });
const gate = (id: string, title: string, message: string): Node => ({ id, title, spec: { type: "humanGate", message } });
const join = (id: string, title: string): Node => ({ id, title, spec: { type: "join", mode: "all" } });
const deliver = (id: string, title: string, from: string): Node => ({ id, title, spec: { type: "deliver", title, from } });
const e = (id: string, from: string, to: string, kind: EdgeKind, maxAttempts?: number): Edge => (kind === "return" ? { id, from, to, kind, maxAttempts: maxAttempts ?? 2 } : { id, from, to, kind });

const base = { schema: 1, approval: "edit" as const, budget: { maxTokens: 600000, maxSeconds: 5400 }, inputs: [{ id: "task", label: "What should be built?", required: true, maxChars: 4000 }] };

export const demoEmpty: LoopDef = { ...base, id: "new-loop", name: "New loop", description: "", nodes: [], edges: [] };

/** Build, test, review, sign off: three bounded returns to Build. */
export const demoBuildReview: LoopDef = {
  ...base,
  id: "build-and-review",
  name: "Build and review",
  description: "Build a change, test it, have it reviewed and ask for sign-off.",
  nodes: [
    agent("build", "Build", "coder", "claude-sonnet-5-5", { writes: ["src"] }),
    script("tests", "Tests", ["cargo", "test"]),
    agent("review", "Review", "reviewer", "gpt-5.5", {}, "codex"),
    gate("signoff", "Sign-off", "Approve the result or send it back."),
    deliver("ship", "Deliver", "build"),
  ],
  edges: [
    e("e1", "build", "tests", "success"),
    e("e2", "tests", "review", "success"),
    e("e3", "review", "signoff", "success"),
    e("e4", "signoff", "ship", "approved"),
    e("r1", "tests", "build", "return", 3),
    e("r2", "review", "build", "return", 3),
  ],
};

/** The designer mock of the plan: two parallel implementations, a join, a review and tests, two returns. */
export const demoParallel: LoopDef = {
  ...base,
  id: "parallel-build",
  name: "Parallel build",
  description: "Plan, approve, build API and UI in parallel, review, test, approve, deliver.",
  approval: "ask",
  nodes: [
    agent("plan", "Plan", "architect", "claude-opus-5-5"),
    gate("approve-plan", "Approve plan", "Is the plan right?"),
    agent("impl-api", "Implement API", "coder", "claude-sonnet-5-5", { place: { kind: "server", id: "build-box" }, writes: ["api"] }),
    agent("impl-ui", "Implement UI", "coder", "claude-sonnet-5-5", { place: { kind: "local" }, writes: ["ui"] }),
    join("merge", "Merge branches"),
    agent("review", "Review", "reviewer", "gpt-5.5", { approval: "readOnly" }, "codex"),
    script("tests", "Tests", ["pnpm", "test"]),
    gate("approve-result", "Approve result", "Look at the diff and decide."),
    deliver("ship", "Deliver", "impl-api"),
  ],
  edges: [
    e("e1", "plan", "approve-plan", "success"),
    e("e2", "approve-plan", "impl-api", "approved"),
    e("e3", "approve-plan", "impl-ui", "approved"),
    e("e4", "impl-api", "merge", "success"),
    e("e5", "impl-ui", "merge", "success"),
    e("e6", "merge", "review", "success"),
    e("e7", "review", "tests", "success"),
    e("e8", "tests", "approve-result", "success"),
    e("e9", "approve-result", "ship", "approved"),
    e("r1", "review", "impl-api", "return", 3),
    e("r2", "approve-result", "impl-ui", "return", 2),
  ],
};

/** A loop with typical mistakes, and the report the backend would give for it (hand written: the validator is Rust). */
export const demoInvalid: LoopDef = {
  ...base,
  id: "needs-work",
  name: "Needs work",
  description: "",
  nodes: [
    agent("draft", "Draft", "writer", "claude-sonnet-5-5"),
    agent("check", "Check", "reviewer", "claude-haiku-5-5"),
    script("lint", "Lint", ["bash", "-c", "make lint"]),
    deliver("ship", "Deliver", "draft"),
    agent("stray", "Stray note", "writer", "claude-haiku-5-5"),
  ],
  edges: [e("e1", "draft", "check", "success"), e("e2", "check", "lint", "success"), e("e3", "lint", "ship", "success"), e("r1", "lint", "draft", "return", 9)],
};
export const demoInvalidReport: Report = {
  errors: [
    { code: "multipleStarts", nodes: ["draft", "stray"] },
    { code: "unreachable", node: "stray" },
    { code: "deadEnd", node: "stray" },
    { code: "deliverNotAfterGate", node: "ship" },
    { code: "shellInline", node: "lint" },
    { code: "returnAttempts", edge: "r1", found: 9 },
  ],
  warnings: [{ code: "unusedInput", input: "task" }, { code: "parallelWriteOverlap", a: "draft", b: "stray", path: "docs" }],
};

const ns = (status: NodeState["status"], attempts: number, extra: Partial<NodeState> = {}): NodeState => ({ status, attempts, lastOutcome: null, versions: [], tokens: null, durationMs: null, feedback: null, error: null, note: null, ...extra });
const ver = (version: number, summary: string) => ({ version, hash: "0".repeat(64), bytes: 1200, summary, createdMs: 0 });

/** A run of demoParallel half way: review returned the API work once. */
export const demoRun: RunState = {
  schema: 1,
  runId: "run-demo",
  loopId: "parallel-build",
  defHash: "0".repeat(64),
  inputs: { task: "Add an export endpoint" },
  userMode: "ask",
  runMode: "ask",
  status: { state: "running" },
  budget: { maxTokens: 600000, maxSeconds: 5400 },
  tokensUsed: 312_400,
  elapsedMs: 1_141_000,
  baselineTokens: 0,
  baselineElapsedMs: 0,
  startedMs: 0,
  updatedMs: 0,
  nodes: {
    plan: ns("succeeded", 1, { tokens: 18_200, durationMs: 134_000, versions: [ver(1, "plan.md")] }),
    "approve-plan": ns("succeeded", 1, { durationMs: 41_000, note: "split the API first" }),
    "impl-api": ns("running", 2, { tokens: 142_000, durationMs: 362_000, versions: [ver(1, "patch")] }),
    "impl-ui": ns("succeeded", 1, { tokens: 96_000, durationMs: 288_000, versions: [ver(1, "patch")] }),
    merge: ns("idle", 0),
    review: ns("idle", 1, { tokens: 56_200, durationMs: 90_000, versions: [ver(1, "review.md")] }),
    tests: ns("idle", 0),
    "approve-result": ns("idle", 0),
    ship: ns("idle", 0),
  },
  edges: { e1: "arrived", e2: "arrived", e3: "arrived", e4: "dead", e5: "arrived" },
  returns: { r1: 1 },
  pendingDeliver: null,
  spentGestures: [],
  nextSeq: 1,
  events: [],
};

/** A waiting-for-you and a failed step, for the status overlay of the screenshots. */
export const demoRunMixed: RunState = {
  ...demoRun,
  nodes: {
    ...demoRun.nodes,
    "impl-api": ns("succeeded", 2, { tokens: 142_000, durationMs: 362_000, versions: [ver(1, "patch"), ver(2, "patch")] }),
    merge: ns("succeeded", 1, { durationMs: 1000 }),
    review: ns("succeeded", 2, { tokens: 80_000, durationMs: 120_000, versions: [ver(1, "review.md"), ver(2, "review.md")] }),
    tests: ns("failed", 1, { durationMs: 33_000, error: "2 tests failed" }),
    "approve-result": ns("waitingGate", 1),
  },
  edges: { ...demoRun.edges, e4: "arrived", e6: "arrived", e7: "arrived", e8: "arrived" },
  returns: { r1: 2, r2: 0 },
};

/** `n` steps in a lattice of chains and fan-outs: the performance scenario. The backend caps real loops at 64 steps. */
export function bigLoop(n: number): LoopDef {
  const nodes: Node[] = [];
  const edges: Edge[] = [];
  const cols = Math.max(1, Math.round(Math.sqrt(n / 2)));
  for (let i = 0; i < n; i++) nodes.push(agent(`n-${i}`, `Step ${i}`, "coder", "claude-sonnet-5-5"));
  for (let i = 0; i < n; i++) {
    if (i + cols < n) edges.push(e(`e-${i}-a`, `n-${i}`, `n-${i + cols}`, "success"));
    if (i % cols !== cols - 1 && i + 1 < n && i % 3 === 0) edges.push(e(`e-${i}-b`, `n-${i}`, `n-${i + 1}`, "always"));
  }
  return { ...base, id: "big", name: "Big", nodes, edges };
}

export const DEMOS = { empty: demoEmpty, buildReview: demoBuildReview, parallel: demoParallel, invalid: demoInvalid } as const;
