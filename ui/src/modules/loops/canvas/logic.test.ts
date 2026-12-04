import { describe, expect, it } from "vitest";
import type { LoopDef } from "../../../bindings/loops";
import { bigLoop, demoBuildReview, demoEmpty, demoInvalid, demoParallel } from "./demo";
import { NODE_H, NODE_W, contains, distToSegment, inPort, outPort, rectOf, snap, union } from "./geometry";
import { autoLayout, boundsOf, manualPositions, resolvePositions } from "./layout";
import { ancestors, descendants, indexOf, layers, returnBody, stagesOf, topo } from "./model";
import { canConnect, kindsFor, legalKinds, legalTargets, whyNot } from "./rules";
import { forwardGeom, returnGeom, returnLanes } from "./edges";
import { hitEdge, hitNode, hitPort, nodesInRect } from "./hit";
import { centerOn, fit, panBy, toScreen, toWorld, visibleWorld, wheelView, zoomAt, MAX_K, MIN_K } from "./viewport";

const stageIds = (d: LoopDef) => stagesOf(indexOf(d)).map((s) => s.nodes);

describe("model", () => {
  it("derives the same stages as the backend (longest forward path, returns ignored)", () => {
    expect(stageIds(demoBuildReview)).toEqual([["build"], ["tests"], ["review"], ["signoff"], ["ship"]]);
    expect(stageIds(demoParallel)).toEqual([["plan"], ["approve-plan"], ["impl-api", "impl-ui"], ["merge"], ["review"], ["tests"], ["approve-result"], ["ship"]]);
  });
  it("orders forward edges topologically and rejects a forward cycle", () => {
    expect(topo(indexOf(demoParallel))?.[0]).toBe("plan");
    const cyc: LoopDef = { ...demoBuildReview, edges: [...demoBuildReview.edges, { id: "x", from: "review", to: "build", kind: "success" }] };
    expect(topo(indexOf(cyc))).toBeNull();
    expect(layers(indexOf(cyc)).size).toBe(cyc.nodes.length); // still drawable
  });
  it("finds ancestors, descendants and the body of a return", () => {
    const ix = indexOf(demoBuildReview);
    expect([...ancestors(ix, "review")].sort()).toEqual(["build", "tests"]);
    expect([...descendants(ix, "tests")].sort()).toEqual(["review", "ship", "signoff"]);
    expect([...returnBody(ix, ix.edges.get("r2")!)].sort()).toEqual(["build", "review", "tests"]);
  });
});

describe("connect rules", () => {
  it("allows each source type only its edge kinds", () => {
    expect(kindsFor("agent")).toEqual(["success", "failure", "always", "return"]);
    expect(kindsFor("humanGate")).toEqual(["approved", "rejected", "return"]);
    expect(kindsFor("deliver")).toEqual([]);
  });
  it("refuses an edge from a delivery, to an unknown step, a self loop and a forward cycle", () => {
    expect(whyNot(demoBuildReview, "ship", "build", "success")).toBe("fromDeliver");
    expect(whyNot(demoBuildReview, "build", "nope", "success")).toBe("unknownNode");
    expect(whyNot(demoBuildReview, "build", "build", "success")).toBe("selfLoop");
    expect(whyNot(demoBuildReview, "review", "build", "success")).toBe("wouldCycle");
    expect(whyNot(demoBuildReview, "build", "signoff", "approved")).toBe("kindNotAllowed");
  });
  it("allows one failure, approved, rejected and return edge per step and no duplicates", () => {
    expect(whyNot(demoBuildReview, "tests", "build", "return")).toBe("duplicate");
    expect(whyNot(demoBuildReview, "tests", "build", "return")).toBe("duplicate");
    expect(whyNot(demoBuildReview, "tests", "signoff", "return")).toBe("oncePerStep");
    expect(whyNot(demoBuildReview, "build", "review", "return")).toBe("notBackEdge");
    expect(whyNot(demoBuildReview, "tests", "ship", "success")).toBe("none");
    expect(whyNot(demoBuildReview, "signoff", "ship", "approved")).toBe("duplicate");
    expect(whyNot(demoBuildReview, "signoff", "build", "approved")).toBe("oncePerStep");
  });
  it("lets a return go back to an earlier step or to itself, never forward", () => {
    expect(canConnect(demoBuildReview, "signoff", "tests", "return")).toBe(true);
    expect(canConnect(demoBuildReview, "build", "build", "return")).toBe(true);
    expect(canConnect(demoBuildReview, "build", "review", "return")).toBe(false);
  });
  it("lists the legal kinds and targets in a stable order", () => {
    expect(legalKinds(demoBuildReview, "signoff", "build")).toEqual(["return"]);
    expect(legalKinds(demoBuildReview, "build", "review")).toEqual(["success", "failure", "always"]);
    expect(legalTargets(demoBuildReview, "ship")).toEqual([]);
    expect(legalTargets(demoBuildReview, "build")).toContain("build"); // a return to itself
  });
});

describe("geometry", () => {
  it("snaps to the grid and finds ports", () => {
    expect(snap(29)).toBe(20);
    expect(snap(31)).toBe(40);
    const r = rectOf({ x: 100, y: 40 });
    expect(inPort(r)).toEqual({ x: 100, y: 40 + NODE_H / 2 });
    expect(outPort(r)).toEqual({ x: 100 + NODE_W, y: 40 + NODE_H / 2 });
    expect(contains(r, { x: 101, y: 41 })).toBe(true);
    expect(union([r, rectOf({ x: 400, y: 300 })])).toEqual({ x: 100, y: 40, w: 300 + NODE_W, h: 260 + NODE_H });
    expect(distToSegment({ x: 5, y: 5 }, { x: 0, y: 0 }, { x: 10, y: 0 })).toBe(5);
  });
});

describe("layout", () => {
  it("is deterministic and puts each stage in its own column", () => {
    const a = autoLayout(demoParallel);
    const b = autoLayout(structuredClone(demoParallel));
    expect([...a]).toEqual([...b]);
    const col = (id: string) => a.get(id)!.x;
    expect(col("impl-api")).toBe(col("impl-ui"));
    expect(col("plan")).toBeLessThan(col("approve-plan"));
    expect(col("approve-plan")).toBeLessThan(col("impl-api"));
    expect(a.get("impl-api")!.y).not.toBe(a.get("impl-ui")!.y);
  });
  it("snaps every automatic position to the grid and never overlaps two boxes", () => {
    for (const def of [demoParallel, demoBuildReview, demoInvalid, bigLoop(120)]) {
      const pos = [...autoLayout(def).values()];
      for (const p of pos) {
        expect(p.x % 20).toBe(0);
        expect(p.y % 20).toBe(0);
      }
      for (let i = 0; i < pos.length; i++) for (let j = i + 1; j < pos.length; j++) expect(Math.abs(pos[i].x - pos[j].x) >= NODE_W || Math.abs(pos[i].y - pos[j].y) >= NODE_H).toBe(true);
    }
  });
  it("keeps manual positions and lays the rest around them", () => {
    const moved: LoopDef = { ...demoBuildReview, nodes: demoBuildReview.nodes.map((n) => (n.id === "tests" ? { ...n, layout: { x: 1000, y: 600 } } : n)) };
    expect(manualPositions(moved).get("tests")).toEqual({ x: 1000, y: 600 });
    const pos = resolvePositions(moved);
    expect(pos.get("tests")).toEqual({ x: 1000, y: 600 });
    expect(pos.get("build")).toBeDefined();
    expect(resolvePositions(demoEmpty).size).toBe(0);
    expect(boundsOf(new Map())).toBeNull();
  });
  it("ignores a half-set layout (only x)", () => {
    const half: LoopDef = { ...demoBuildReview, nodes: demoBuildReview.nodes.map((n) => (n.id === "build" ? { ...n, layout: { x: 500, y: null } } : n)) };
    expect(manualPositions(half).has("build")).toBe(false);
  });
});

describe("edge routing and hit-testing", () => {
  const pos = resolvePositions(demoBuildReview);
  const order = demoBuildReview.nodes.map((n) => n.id);
  it("routes a forward edge port to port and a return under both boxes on its own lane", () => {
    const a = rectOf(pos.get("build")!);
    const b = rectOf(pos.get("tests")!);
    const f = forwardGeom("e1", a, b);
    expect(f.from).toEqual(outPort(a));
    expect(f.to).toEqual(inPort(b));
    const r = returnGeom("r1", b, a, 0);
    expect(r.label.y).toBeGreaterThan(Math.max(a.y + a.h, b.y + b.h));
    expect(returnGeom("r1", b, a, 2).label.y).toBeGreaterThan(r.label.y);
    const lanes = returnLanes(demoBuildReview, pos);
    expect(lanes.get("r1")).toBe(0);
    expect(lanes.get("r2")).toBe(1);
    expect(returnGeom("s", a, a, 0).points.length).toBeGreaterThan(2);
  });
  it("hits the topmost box, ports, edges and marquee areas", () => {
    const p = pos.get("tests")!;
    expect(hitNode(pos, { x: p.x + 10, y: p.y + 10 }, order)).toBe("tests");
    expect(hitNode(pos, { x: -500, y: -500 }, order)).toBeNull();
    expect(hitPort(pos, { x: p.x + NODE_W + 2, y: p.y + NODE_H / 2 }, order)).toEqual({ id: "tests", side: "out" });
    expect(hitPort(pos, { x: p.x - 3, y: p.y + NODE_H / 2 }, order, ["out"])).toBeNull();
    const g = forwardGeom("e2", rectOf(pos.get("tests")!), rectOf(pos.get("review")!));
    expect(hitEdge([g], g.label)).toBe("e2");
    expect(hitEdge([g], { x: g.label.x, y: g.label.y + 80 })).toBeNull();
    expect(nodesInRect(pos, { x: p.x + 5, y: p.y + 5, w: 5, h: 5 })).toEqual(["tests"]);
    expect(nodesInRect(pos, { x: p.x + 5, y: p.y + 5, w: 5, h: 5 }, true)).toEqual([]);
    expect(nodesInRect(pos, { x: -1000, y: -1000, w: 9000, h: 9000 }, true).length).toBe(order.length);
  });
  it("hit-tests 200 steps well under a frame", () => {
    const big = resolvePositions(bigLoop(200));
    const ids = [...big.keys()];
    const t0 = performance.now();
    for (let i = 0; i < 1000; i++) hitNode(big, { x: (i * 37) % 3000, y: (i * 53) % 3000 }, ids);
    expect((performance.now() - t0) / 1000).toBeLessThan(0.5); // ms per hit-test
  });
});

describe("viewport", () => {
  const v = { x: 30, y: 20, k: 1 };
  it("converts between screen and world and zooms around a fixed point", () => {
    expect(toWorld(v, toScreen(v, { x: 7, y: 9 }))).toEqual({ x: 7, y: 9 });
    const at = { x: 200, y: 100 };
    const z = zoomAt(v, at, 2);
    expect(toWorld(z, at).x).toBeCloseTo(toWorld(v, at).x);
    expect(toWorld(z, at).y).toBeCloseTo(toWorld(v, at).y);
    expect(zoomAt(v, at, 1000).k).toBe(MAX_K);
    expect(zoomAt(v, at, 0.0001).k).toBe(MIN_K);
  });
  it("fits bounds in the view and centres on a point", () => {
    const size = { w: 800, h: 600 };
    const f = fit({ x: 0, y: 0, w: 2000, h: 1000 }, size);
    const vis = visibleWorld(f, size);
    expect(vis.x).toBeLessThanOrEqual(0);
    expect(vis.x + vis.w).toBeGreaterThanOrEqual(2000);
    expect(fit(null, size).k).toBe(1);
    const c = centerOn({ x: 0, y: 0, k: 2 }, { x: 100, y: 50 }, size);
    expect(toScreen(c, { x: 100, y: 50 })).toEqual({ x: 400, y: 300 });
    expect(panBy(v, 5, -5)).toEqual({ x: 35, y: 15, k: 1 });
  });
  it("zooms on ctrl+wheel (pinch) and pans on a plain wheel", () => {
    const e = { deltaX: 0, deltaY: -100, ctrlKey: false, metaKey: false, shiftKey: false };
    expect(wheelView(v, e, { x: 0, y: 0 }).k).toBe(1);
    expect(wheelView(v, e, { x: 0, y: 0 }).y).toBe(120);
    expect(wheelView(v, { ...e, ctrlKey: true }, { x: 0, y: 0 }).k).toBeGreaterThan(1);
    expect(wheelView(v, { ...e, shiftKey: true }, { x: 0, y: 0 }).x).toBe(130);
  });
});
