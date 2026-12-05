import { describe, expect, it } from "vitest";
import { addStep, canDeliver, duration, emptyLoop, intField, isLinear, lastGate, maxAttempts, moveStep, offeredMode, pillOf, progress, rebuildChain, removeStep, returnEdgeOf, returnReason, setReturn, stagesOf, tokens, uniqueId, waitingStep } from "./logic";
import { TEMPLATES } from "./templates";
import type { LoopDef, RunState } from "./types";
import { stagesOfDef, validateDef } from "./validate";

// vitest runs in `ui/`; node's modules are not typed in the app's tsconfig, so they are loaded by name
const fsName = "node:fs";
const fs = (await import(/* @vite-ignore */ fsName)) as { readFileSync(path: string, encoding: "utf8"): string };
const cwd = (globalThis as unknown as { process: { cwd(): string } }).process.cwd();
const names = ["build-and-review", "bugfix-with-repro", "docs-update"];

describe("templates", () => {
  it("are exactly the engine's fixture files (crates/loops/tests/fixtures)", () => {
    for (const n of names) {
      const file = JSON.parse(fs.readFileSync(`${cwd}/../crates/loops/tests/fixtures/${n}.json`, "utf8"));
      expect(TEMPLATES.find((t) => t.id === n), n).toEqual(file);
    }
  });

  it("all validate and have stages, including the demo twin of the validator", () => {
    for (const t of TEMPLATES) {
      const r = validateDef(t);
      expect(r.errors.map((e) => e.message), t.id).toEqual([]);
      expect(stagesOfDef(t)!.length).toBeGreaterThan(1);
    }
  });
});

function chain(): LoopDef {
  let d = emptyLoop();
  d = { ...d, id: "mine", name: "Mine" };
  d = addStep(d, "agent");
  d = addStep(d, "script");
  d = addStep(d, "humanGate");
  d = addStep(d, "deliver");
  return d;
}

describe("the ordered step list", () => {
  it("chains neighbours with success edges and approved after a gate", () => {
    const d = chain();
    expect(d.nodes.map((n) => n.spec.type)).toEqual(["agent", "script", "humanGate", "deliver"]);
    expect(d.edges.map((e) => [e.from, e.to, e.kind])).toEqual([
      ["agent", "script", "success"],
      ["script", "approval", "success"],
      ["approval", "deliver", "approved"],
    ]);
    expect(isLinear(d)).toBe(true);
  });

  it("gives every new step an id nobody has", () => {
    let d = emptyLoop();
    for (let i = 0; i < 4; i++) d = addStep(d, "agent");
    expect(new Set(d.nodes.map((n) => n.id)).size).toBe(4);
    expect(uniqueId("Build It!", ["build-it"])).toBe("build-it-2");
    expect(uniqueId("", [])).toBe("step");
  });

  it("inserts after a position and rebuilds the chain", () => {
    const d = addStep(chain(), "agent", 1);
    expect(d.nodes[1].spec.type).toBe("agent");
    expect(d.edges.filter((e) => e.kind !== "return")).toHaveLength(d.nodes.length - 1);
  });

  it("moves a step and keeps the edges a plain chain", () => {
    const d = moveStep(chain(), 0, 1);
    expect(d.nodes.map((n) => n.spec.type)).toEqual(["script", "agent", "humanGate", "deliver"]);
    expect(d.edges.map((e) => `${e.from}>${e.to}`)).toEqual(["script>agent", "agent>approval", "approval>deliver"]);
    expect(moveStep(d, 0, 9)).toBe(d);
  });

  it("removes a step, rewires its neighbours and drops its return edges", () => {
    let d = chain();
    d = setReturn(d, "script", "agent", 3);
    d = removeStep(d, "script");
    expect(d.nodes.map((n) => n.id)).toEqual(["agent", "approval", "deliver"]);
    expect(d.edges.some((e) => e.kind === "return")).toBe(false);
    expect(d.edges.map((e) => `${e.from}>${e.to}`)).toEqual(["agent>approval", "approval>deliver"]);
  });

  it("empties a delivery's source when that step is removed", () => {
    let d = chain();
    d = { ...d, nodes: d.nodes.map((n) => (n.spec.type === "deliver" ? { ...n, spec: { ...n.spec, from: "agent" } } : n)) };
    d = removeStep(d, "agent");
    const del = d.nodes.find((n) => n.spec.type === "deliver")!;
    expect(del.spec.type === "deliver" && del.spec.from).toBe("");
  });

  it("refuses more than 64 steps", () => {
    let d = emptyLoop();
    for (let i = 0; i < 70; i++) d = addStep(d, "agent");
    expect(d.nodes).toHaveLength(64);
  });

  it("knows a loop with a join or a path of its own is not a plain list", () => {
    expect(isLinear(TEMPLATES[0])).toBe(true);
    const branchy = { ...chain(), edges: [...chain().edges, { id: "x", from: "agent", to: "approval", kind: "failure" as const }] };
    expect(isLinear(branchy)).toBe(false);
    expect(isLinear(addStep(chain(), "join"))).toBe(false);
  });
});

describe("return edges", () => {
  it("sets, changes and clears the one return edge of a step", () => {
    let d = chain();
    d = setReturn(d, "approval", "agent", 2);
    expect(returnEdgeOf(d, "approval")).toMatchObject({ kind: "return", to: "agent", maxAttempts: 2 });
    d = setReturn(d, "approval", "script", 9);
    expect(returnEdgeOf(d, "approval")).toMatchObject({ to: "script", maxAttempts: 5 });
    expect(d.edges.filter((e) => e.kind === "return")).toHaveLength(1);
    d = setReturn(d, "approval", undefined);
    expect(returnEdgeOf(d, "approval")).toBeUndefined();
  });

  it("keeps the return edge when the chain is rebuilt", () => {
    let d = setReturn(chain(), "script", "agent", 3);
    d = rebuildChain(moveStep(d, 2, 3));
    expect(returnEdgeOf(d, "script")).toBeDefined();
  });

  it("counts how often a step can run: once plus every round of a return that restarts it", () => {
    const d = TEMPLATES[0];
    expect(maxAttempts(d, "build")).toBe(1 + 3 + 2 + 1);
    expect(maxAttempts(d, "tests")).toBe(1 + 3 + 2 + 1);
    expect(maxAttempts(d, "ship")).toBe(1);
  });
});

describe("validation of what the list builds", () => {
  it("a new empty agent step is not valid until it has a prompt, and points at the step", () => {
    const d = addStep({ ...emptyLoop(), id: "mine" }, "agent");
    const r = validateDef(d);
    expect(r.ok).toBe(false);
    const issue = r.errors.find((e) => e.issue.code === "field")!;
    expect(issue.nodeIds).toEqual(["agent"]);
  });

  it("a delivery needs a gate right before it, and the issue names the step and the edge", () => {
    let d = addStep(addStep({ ...emptyLoop(), id: "mine" }, "agent"), "deliver");
    d = { ...d, nodes: d.nodes.map((n) => (n.spec.type === "agent" ? { ...n, spec: { ...n.spec, prompt: "do it" } } : n.spec.type === "deliver" ? { ...n, spec: { ...n.spec, from: "agent", title: "x" } } : n)) };
    const r = validateDef(d);
    const i = r.errors.find((e) => e.issue.code === "deliverNotAfterGate")!;
    expect(i.nodeIds).toEqual(["deliver"]);
    expect(i.edgeIds.length).toBe(1);
  });

  it("refuses git, shell text, a widened mode and a missing budget", () => {
    const d = chain();
    const bad: LoopDef = {
      ...d,
      budget: { maxTokens: null, maxSeconds: 60 },
      approval: "ask",
      nodes: d.nodes.map((n) => (n.spec.type === "script" ? { ...n, spec: { ...n.spec, argv: ["git", "push"] } } : n.spec.type === "agent" ? { ...n, spec: { ...n.spec, prompt: "x {{inputs.nope}}", approval: "automatic" as const } } : n)),
    };
    const codes = validateDef(bad).errors.map((e) => e.issue.code);
    expect(codes).toEqual(expect.arrayContaining(["noRunBudget", "scriptProgramForbidden", "approvalWidens", "unknownInput"]));
  });

  it("a dead end and a cycle are found", () => {
    const d = chain();
    const noGate = { ...d, nodes: d.nodes.filter((n) => n.spec.type !== "humanGate" && n.spec.type !== "deliver") };
    expect(validateDef({ ...noGate, edges: [] }).errors.map((e) => e.issue.code)).toContain("deadEnd");
    const cyc = { ...d, edges: [...d.edges, { id: "c", from: "script", to: "agent", kind: "success" as const }] };
    expect(validateDef(cyc).errors.map((e) => e.issue.code)).toContain("cycleWithoutReturn");
  });
});

function state(over: Partial<RunState> = {}): RunState {
  return { schema: 1, runId: "r", loopId: "l", inputs: {}, userMode: "ask", runMode: "ask", status: { state: "running" }, budget: { maxTokens: 1000, maxSeconds: 60 }, tokensUsed: 0, elapsedMs: 0, startedMs: 0, updatedMs: 0, nodes: {}, edges: {}, returns: {}, pendingDeliver: null, delivering: null, events: [], ...over };
}
const n = (status: RunState["nodes"][string]["status"], over: Partial<RunState["nodes"][string]> = {}) => ({ status, attempts: 0, lastOutcome: null, versions: [], tokens: 0, durationMs: 0, feedback: null, error: null, note: null, ...over });

describe("the run view", () => {
  const def = chain();
  it("maps the engine's states to the pills", () => {
    expect(["idle", "ready", "running", "waitingGate", "waitingDeliver", "succeeded", "failed", "skipped"].map((s) => pillOf(s as never))).toEqual(["waiting", "ready", "running", "approval", "approval", "done", "failed", "skipped"]);
  });

  it("counts progress and finds the step that waits for the person", () => {
    const s = state({ nodes: { agent: n("succeeded"), script: n("succeeded"), approval: n("waitingGate"), deliver: n("idle") } });
    expect(progress(def, s)).toEqual({ done: 2, total: 4, ratio: 0.5 });
    expect(waitingStep(def, s)).toBe("approval");
  });

  it("derives stages, and falls back to one stage per step", () => {
    expect(stagesOf(def, undefined).map((x) => x.nodes)).toEqual([["agent"], ["script"], ["approval"], ["deliver"]]);
    expect(stagesOf(def, [{ index: 0, nodes: ["agent", "script"] }]).length).toBe(1);
  });

  it("Deliver is on only when a delivery waits, nothing is under way and the last gate was approved", () => {
    const req = { requestId: "q", runId: "r", nodeId: "deliver", title: "t", fromStep: "agent", version: 1, contentHash: "h", summary: "s", createdMs: 0 };
    const approved = state({ pendingDeliver: req, nodes: { approval: n("succeeded", { lastOutcome: "approved" }) } });
    expect(canDeliver(def, approved)).toBe(true);
    expect(canDeliver(def, state({ pendingDeliver: req, nodes: { approval: n("failed", { lastOutcome: "rejected" }) } }))).toBe(false);
    expect(canDeliver(def, state({ pendingDeliver: req, nodes: { approval: n("waitingGate") } }))).toBe(false);
    expect(canDeliver(def, { ...approved, delivering: "q" })).toBe(false);
    expect(canDeliver(def, { ...approved, status: { state: "paused" } })).toBe(false);
    expect(canDeliver(def, state({ nodes: { approval: n("succeeded", { lastOutcome: "approved" }) } }))).toBe(false);
    expect(lastGate(def)?.id).toBe("approval");
  });

  it("says why a step ran again", () => {
    const s = state({ nodes: { agent: n("running", { feedback: { from: "script", text: "FAIL a\nmore" } }) }, events: [{ seq: 1, atMs: 0, node: "agent", what: "return:r-script" }] });
    expect(returnReason(s, "agent")).toEqual({ edge: "r-script", from: "script", text: "FAIL a\nmore" });
    expect(returnReason(s, "script")).toBeUndefined();
  });

  it("formats time and tokens", () => {
    expect(duration(12_000)).toBe("12s");
    expect(duration(245_000)).toBe("4m 05s");
    expect(duration(3_720_000)).toBe("1h 02m");
    expect(tokens(842)).toBe("842");
    expect(tokens(12_400)).toBe("12k");
    expect(tokens(1_200_000)).toBe("1.20M");
    expect(intField("", 1, 5, 3)).toBe(3);
    expect(intField("99", 1, 5, 3)).toBe(5);
    expect(intField("x", 1, 5, 3)).toBe(3);
  });

  it("offers no review mode: only the engine's four", () => {
    expect([offeredMode("ask"), offeredMode("edit"), offeredMode("automatic"), offeredMode("readOnly"), offeredMode("bypass"), offeredMode("aiReview" as never)]).toEqual([true, true, true, true, false, false]);
  });
});
