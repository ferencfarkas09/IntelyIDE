import { describe, expect, it } from "vitest";
import type { LoopDef } from "../../../bindings/loops";
import { bigLoop, demoBuildReview, demoEmpty, demoInvalid, demoInvalidReport, demoParallel, demoRun, demoRunMixed } from "./demo";
import { History } from "./history";
import { buildIssueMap, issueTargets, worst } from "./issues";
import { miniModel, miniToWorld } from "./minimapModel";
import { linkCycleKind, linkMove, neighbour, readingOrder, startLink } from "./nav";
import { addEdge, addNode, arrange, clipFromText, clipToText, copyItems, duplicateItems, LIMITS, moveNodes, pasteClip, removeItems, setEdgeKind, setMaxAttempts, updateNode } from "./ops";
import { buildOverlay, compactNumber, duration } from "./overlay";
import { resolvePositions } from "./layout";
import { indexOf } from "./model";

const fixtures = import.meta.glob<string>("../../../../../crates/loops/tests/fixtures/*.json", { query: "?raw", import: "default", eager: true });
const strip = (d: LoopDef): unknown => JSON.parse(JSON.stringify({ ...d, nodes: d.nodes.map(({ layout: _l, ...n }) => n) }));

describe("ops", () => {
  it("adds a node at a snapped position with a fresh id and refuses past the backend limit", () => {
    const r = addNode(demoBuildReview, "agent", { x: 33, y: 47 })!;
    expect(r.id).toBe("agent-1");
    expect(r.def.nodes.at(-1)!.layout).toEqual({ x: 40, y: 40 });
    expect(addNode(r.def, "agent", { x: 0, y: 0 })!.id).toBe("agent-2");
    expect(addNode(demoBuildReview, "deliver", { x: 0, y: 0 })!.def.nodes.at(-1)!.spec).toMatchObject({ type: "deliver", from: "review" });
    expect(addNode(bigLoop(LIMITS.nodes), "join", { x: 0, y: 0 })).toBeNull();
  });
  it("connects with the first legal kind, gives returns default attempts and refuses illegal edges", () => {
    const a = addEdge(demoBuildReview, "build", "review")!;
    expect(a.def.edges.at(-1)).toMatchObject({ from: "build", to: "review", kind: "success" });
    expect(addEdge(demoBuildReview, "review", "build", "success")).toBeNull();
    const r = addEdge(demoBuildReview, "signoff", "build", "return")!;
    expect(r.def.edges.at(-1)).toMatchObject({ kind: "return", maxAttempts: 2 });
    expect(r.id).toBe("r-1");
    expect(addEdge(demoBuildReview, "ship", "build")).toBeNull();
  });
  it("changes an edge kind only to a legal one and keeps attempts in step with the kind", () => {
    const withFail = addEdge(demoBuildReview, "build", "review")!.def;
    const id = withFail.edges.at(-1)!.id;
    expect(setEdgeKind(withFail, id, "failure")!.edges.at(-1)).toEqual({ id, from: "build", to: "review", kind: "failure" });
    expect(setEdgeKind(withFail, id, "approved")).toBeNull();
    const back = setEdgeKind(demoBuildReview, "r1", "success");
    expect(back).toBeNull(); // would close a forward cycle
    expect(setMaxAttempts(demoBuildReview, "r1", 99).edges.find((e) => e.id === "r1")!.maxAttempts).toBe(5);
    expect(setMaxAttempts(demoBuildReview, "r1", 0).edges.find((e) => e.id === "r1")!.maxAttempts).toBe(1);
    expect(setMaxAttempts(demoBuildReview, "e1", 3)).toEqual(demoBuildReview);
  });
  it("moves nodes by a snapped delta and fixes unplaced nodes where they are drawn so nothing jumps", () => {
    const before = resolvePositions(demoBuildReview);
    const moved = moveNodes(demoBuildReview, new Set(["tests"]), 47, 13);
    const after = resolvePositions(moved);
    expect(after.get("tests")).toEqual({ x: before.get("tests")!.x + 40, y: before.get("tests")!.y + 20 });
    for (const id of ["build", "review", "signoff", "ship"]) expect(after.get(id)).toEqual(before.get(id));
    expect(moved.nodes.every((n) => typeof n.layout?.x === "number")).toBe(true);
    expect(moveNodes(moved, new Set(), 20, 20).nodes).toEqual(moved.nodes.map((n) => n)); // identity-preserving no-op
  });
  it("arranges only unplaced nodes by default and everything on reset", () => {
    const placed = moveNodes(demoBuildReview, new Set(["tests"]), 400, 400);
    const kept = arrange(placed, true);
    expect(kept.nodes.find((n) => n.id === "tests")!.layout).toEqual(placed.nodes.find((n) => n.id === "tests")!.layout);
    const reset = arrange(placed, false);
    expect(resolvePositions(reset).get("tests")).toEqual(resolvePositions({ ...demoBuildReview }).get("tests"));
    const part = arrange(placed, true, new Set(["review"]));
    expect(part.nodes.find((n) => n.id === "build")!.layout).toEqual(placed.nodes.find((n) => n.id === "build")!.layout);
  });
  it("deletes nodes with their edges and edges alone", () => {
    const d = removeItems(demoBuildReview, new Set(["build"]));
    expect(d.nodes.map((n) => n.id)).not.toContain("build");
    expect(d.edges.every((e) => e.from !== "build" && e.to !== "build")).toBe(true);
    expect(removeItems(demoBuildReview, new Set(), new Set(["r1"])).edges.map((e) => e.id)).not.toContain("r1");
    expect(removeItems(demoBuildReview, new Set(), new Set())).toBe(demoBuildReview);
  });
  it("updates a node without losing fields it does not know", () => {
    const odd = { ...demoBuildReview, nodes: demoBuildReview.nodes.map((n) => (n.id === "build" ? ({ ...n, future: { a: 1 } } as typeof n) : n)) };
    const u = updateNode(odd, "build", { title: "Make", spec: { role: "architect" } });
    const n = u.nodes[0] as unknown as Record<string, unknown>;
    expect(n.future).toEqual({ a: 1 });
    expect(n.title).toBe("Make");
    expect((n.spec as { role: string; prompt: string }).role).toBe("architect");
    expect(updateNode(u, "build", { title: "" }).nodes[0].title).toBeUndefined();
  });
});

describe("clipboard", () => {
  it("copies steps with the edges between them and pastes with fresh ids and remapped references", () => {
    const clip = copyItems(demoBuildReview, new Set(["build", "tests", "ship"]));
    expect(clip.edges.map((e) => e.id)).toEqual(["e1", "r1"]);
    const r = pasteClip(demoBuildReview, clip, { x: 40, y: 40 })!;
    expect(r.ids).toEqual(["build-1", "tests-1", "ship-1"]);
    const ship = r.def.nodes.find((n) => n.id === "ship-1")!;
    expect(ship.spec).toMatchObject({ from: "build-1" });
    expect(r.def.edges.filter((e) => e.from.endsWith("-1")).every((e) => e.to.endsWith("-1"))).toBe(true);
    expect(new Set(r.def.nodes.map((n) => n.id)).size).toBe(r.def.nodes.length);
    expect(new Set(r.def.edges.map((e) => e.id)).size).toBe(r.def.edges.length);
  });
  it("shifts the paste or puts it at a point, and duplicates", () => {
    const clip = copyItems(demoBuildReview, new Set(["build"]));
    const a = pasteClip(demoBuildReview, clip, { x: 40, y: 40 })!;
    const orig = resolvePositions(clip as unknown as LoopDef);
    expect(a.def.nodes.at(-1)!.layout).toEqual({ x: orig.get("build")!.x + 40, y: orig.get("build")!.y + 40 });
    expect(pasteClip(demoBuildReview, clip, { x: 0, y: 0 }, { x: 200, y: 300 })!.def.nodes.at(-1)!.layout).toEqual({ x: 200, y: 300 });
    expect(duplicateItems(demoBuildReview, new Set(["review"]))!.ids).toEqual(["review-1"]);
    expect(pasteClip(bigLoop(LIMITS.nodes), copyItems(demoBuildReview, new Set(["build"])), { x: 0, y: 0 })).toBeNull();
  });
  it("round-trips through text and rejects anything that is not a selection of this editor", () => {
    const clip = copyItems(demoParallel, new Set(["plan", "approve-plan"]));
    expect(clipFromText(clipToText(clip))).toEqual(clip);
    for (const bad of ["", "nope", "{}", '{"kind":"intely-loop-selection","v":2,"nodes":[],"edges":[]}', JSON.stringify({ ...clip, nodes: [{ id: "A B", spec: { type: "agent" } }] }), JSON.stringify({ ...clip, nodes: [{ id: "x", spec: { type: "shell" } }] }), JSON.stringify({ ...clip, edges: [{ id: 1 }] })]) expect(clipFromText(bad)).toBeNull();
  });
});

describe("serialization round trip", () => {
  const defs = Object.entries(fixtures).map(([path, text]) => [path.split("/").pop()!, JSON.parse(text) as LoopDef] as const);
  it("reads the three backend fixtures", () => expect(defs.map(([n]) => n).sort()).toEqual(["bugfix-with-repro.json", "build-and-review.json", "docs-update.json"]));
  for (const [name, def] of defs) {
    it(`${name} survives edits and undo with only node.layout changed`, () => {
      const edited = moveNodes(arrange(def, false), new Set([def.nodes[0].id]), 40, 40);
      expect(strip(edited)).toEqual(strip(def));
      const added = addNode(edited, "join", { x: 0, y: 0 })!;
      const back = removeItems(added.def, new Set([added.id]));
      expect(strip(back)).toEqual(strip(def));
      expect(JSON.parse(JSON.stringify(edited))).toEqual(edited); // plain JSON, nothing exotic
      expect(edited.nodes.every((n) => Object.keys(n.layout ?? {}).sort().join() === "x,y")).toBe(true);
    });
  }
  it("keeps the identity of nodes and edges it did not touch", () => {
    const m = moveNodes(demoParallel, new Set(["plan"]), 20, 0);
    expect(m.edges).toBe(demoParallel.edges);
    expect(m.nodes.find((n) => n.id === "plan")).not.toBe(demoParallel.nodes.find((n) => n.id === "plan"));
    expect(setPositionsIdentity()).toBe(true);
  });
});
function setPositionsIdentity(): boolean {
  const placed = arrange(demoParallel, false);
  return moveNodes(placed, new Set(), 0, 0) === placed;
}

describe("history", () => {
  const sel = { nodes: [], edges: [] };
  const cmd = (label: string, before: LoopDef, after: LoopDef, key?: string) => ({ label, before, after, selBefore: sel, selAfter: sel, key });
  it("undoes and redoes in order and drops the redo branch on a new edit", () => {
    const h = new History();
    const a = addNode(demoEmpty, "agent", { x: 0, y: 0 })!.def;
    const b = addNode(a, "script", { x: 0, y: 0 })!.def;
    h.push(cmd("add agent", demoEmpty, a));
    h.push(cmd("add script", a, b));
    expect(h.canUndo && !h.canRedo).toBe(true);
    expect(h.undo()!.before).toBe(a);
    expect(h.undo()!.before).toBe(demoEmpty);
    expect(h.undo()).toBeNull();
    expect(h.redo()!.after).toBe(a);
    h.push(cmd("other", a, demoEmpty));
    expect(h.canRedo).toBe(false);
    expect(h.undoLabel).toBe("other");
  });
  it("merges commands of one gesture and ignores no-ops and old entries past the limit", () => {
    const h = new History(3);
    const s1 = moveNodes(demoBuildReview, new Set(["build"]), 20, 0);
    const s2 = moveNodes(s1, new Set(["build"]), 20, 0);
    h.push(cmd("move", demoBuildReview, s1, "move"));
    h.push(cmd("move", s1, s2, "move"));
    expect(h.size).toBe(1);
    expect(h.undo()!.before).toBe(demoBuildReview);
    expect(h.undo()).toBeNull();
    h.push(cmd("noop", s2, s2));
    expect(h.size).toBe(0);
    for (let i = 0; i < 6; i++) h.push(cmd(`c${i}`, i % 2 ? s1 : s2, i % 2 ? s2 : s1));
    expect(h.size).toBe(3);
  });
});

describe("issues", () => {
  it("indexes validation issues by step and edge, and the rest as global", () => {
    const m = buildIssueMap(demoInvalidReport);
    expect(m.errors).toBe(6);
    expect(m.warnings).toBe(2);
    expect(m.byNode.get("stray")!.length).toBe(4);
    expect(worst(m.byNode.get("stray"))).toBe("error");
    expect(worst(m.byNode.get("draft"))).toBe("error");
    expect(m.byEdge.get("r1")!.length).toBe(1);
    expect(m.global.map((f) => f.issue.code)).toEqual(["unusedInput"]);
    expect(worst(undefined)).toBeNull();
    expect(buildIssueMap(null).errors).toBe(0);
  });
  it("names the steps and edges of every issue code", () => {
    expect(issueTargets({ code: "duplicateOutcomeEdge", node: "a", kind: "failure", edges: ["x", "y"] })).toEqual({ nodes: ["a"], edges: ["x", "y"] });
    expect(issueTargets({ code: "edgeNotAllowed", edge: "e", node: "n", kind: "success", from_type: "deliver" })).toEqual({ nodes: ["n"], edges: ["e"] });
    expect(issueTargets({ code: "badId", kind: "edge", id: "X" })).toEqual({ nodes: [], edges: ["X"] });
    expect(issueTargets({ code: "badId", kind: "input", id: "X" })).toEqual({ nodes: [], edges: [] });
    expect(issueTargets({ code: "field", node: null, field: "x", reason: "y" })).toEqual({ nodes: [], edges: [] });
    expect(issueTargets({ code: "cycleWithoutReturn", nodes: ["a", "b"] }).nodes).toEqual(["a", "b"]);
    expect(issueTargets({ code: "noRunBudget" })).toEqual({ nodes: [], edges: [] });
  });
});

describe("run overlay", () => {
  it("maps run state to per-step display, attempts and deliverable versions", () => {
    const o = buildOverlay(demoParallel, demoRun);
    expect(o.nodes.get("impl-api")).toMatchObject({ display: "running", attempt: 2, maxAttempts: 4, versions: [1] });
    expect(o.nodes.get("impl-ui")).toMatchObject({ display: "done", attempt: 1, maxAttempts: 3 });
    expect(o.nodes.get("plan")).toMatchObject({ display: "done", maxAttempts: 1 });
    expect(o.nodes.get("ship")!.display).toBe("pending");
    expect(o.edges.get("r1")).toMatchObject({ taken: 1, max: 3 });
    expect(o.edges.get("e4")!.state).toBe("dead");
    expect(o.progress).toEqual({ done: 3, total: 9 });
    expect(o.tokens).toEqual({ used: 312400, max: 600000 });
    expect(o.elapsedMs.max).toBe(5400000);
    expect(o.stages.length).toBe(8);
  });
  it("shows waiting and failed steps and tolerates a run that has no state for a step", () => {
    const o = buildOverlay(demoParallel, demoRunMixed);
    expect(o.nodes.get("approve-result")!.display).toBe("waiting");
    expect(o.nodes.get("tests")).toMatchObject({ display: "failed", error: "2 tests failed" });
    expect(buildOverlay(demoParallel, { ...demoRun, nodes: {} }).nodes.get("plan")!.display).toBe("pending");
  });
  it("formats numbers and durations", () => {
    expect(compactNumber(950)).toBe("950");
    expect(compactNumber(18200)).toBe("18.2k");
    expect(compactNumber(142000)).toBe("142k");
    expect(compactNumber(2_400_000)).toBe("2.4M");
    expect(duration(41_000)).toBe("41s");
    expect(duration(134_000)).toBe("2m 14s");
    expect(duration(3_900_000)).toBe("1h 05m");
  });
});

describe("minimap", () => {
  it("draws at most one rectangle per cell however many steps there are", () => {
    const pos = resolvePositions(bigLoop(2000));
    const m = miniModel(pos, { w: 180, h: 120 }, { x: 0, y: 0, k: 1 }, { w: 1000, h: 700 }, () => "plain");
    expect(m.rects.length).toBeLessThanOrEqual((180 / 3 + 2) * (120 / 3 + 2));
    expect(m.rects.length).toBeLessThan(2000);
  });
  it("keeps the strongest tone of a cell and maps a minimap point back to the world", () => {
    const pos = new Map([["a", { x: 0, y: 0 }], ["b", { x: 10, y: 0 }]]);
    const m = miniModel(pos, { w: 100, h: 60 }, { x: 0, y: 0, k: 1 }, { w: 400, h: 300 }, (id) => (id === "b" ? "error" : "selected"), 30);
    expect(m.rects.some((r) => r.tone === "error")).toBe(true);
    const w = miniToWorld(m, { x: m.viewport.x, y: m.viewport.y });
    expect(w.x).toBeCloseTo(0);
    expect(w.y).toBeCloseTo(0);
  });
});

describe("navigation and link mode", () => {
  const pos = resolvePositions(demoParallel);
  it("moves focus to the nearest step in the direction pressed", () => {
    expect(neighbour(pos, "plan", "right")).toBe("approve-plan");
    expect(neighbour(pos, "approve-plan", "left")).toBe("plan");
    expect(neighbour(pos, "plan", "left")).toBeNull();
    const upper = pos.get("impl-api")!.y < pos.get("impl-ui")!.y ? "impl-api" : "impl-ui";
    const lower = upper === "impl-api" ? "impl-ui" : "impl-api";
    expect(neighbour(pos, upper, "down")).toBe(lower);
    expect(neighbour(pos, lower, "up")).toBe(upper);
    expect(neighbour(pos, "ghost", "up")).toBeNull();
    expect(readingOrder(pos)[0]).toBe("plan");
  });
  it("starts link mode on a legal target, cycles targets and kinds, and gives up for a delivery", () => {
    const d = demoBuildReview;
    const p = resolvePositions(d);
    expect(startLink(d, "ship", p)).toBeNull();
    const s = startLink(d, "build", p)!;
    expect(s.targets).not.toContain("ghost");
    expect(s.targets[s.index]).toBe("tests");
    expect(s.kind).toBe("failure"); // build -> tests already has its success edge
    const n = linkMove(d, s, 1);
    expect(n.index).toBe((s.index + 1) % s.targets.length);
    expect(linkMove(d, s, -1).index).toBe((s.index - 1 + s.targets.length) % s.targets.length);
    const toReview = { ...s, index: s.targets.indexOf("review"), kind: "success" as const };
    expect(linkCycleKind(d, toReview).kind).toBe("failure");
    expect(linkCycleKind(d, linkCycleKind(d, linkCycleKind(d, toReview))).kind).toBe("success");
    const gate = startLink(d, "signoff", p)!;
    expect(["return", "rejected", "approved"]).toContain(gate.kind);
    expect(indexOf(d).nodes.size).toBe(5);
  });
});
