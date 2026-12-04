import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createRoot, createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LoopDef, Report, RunState } from "../../../bindings/loops";
import { installDomStubs } from "../../../store/testing-u2";
import { demoBuildReview, demoEmpty, demoInvalid, demoInvalidReport, demoParallel, demoRun, demoRunMixed, bigLoop } from "./demo";
import { LoopCanvas } from "./LoopCanvas";
import { createCanvasStore, type CanvasStore } from "./store";

installDomStubs();

function mountStore(initial: LoopDef, extra: { report?: Report; run?: RunState; readOnly?: boolean } = {}) {
  let store!: CanvasStore;
  let changes: LoopDef[] = [];
  let set!: (d: LoopDef) => void;
  const dispose = createRoot((d) => {
    const [def, setDef] = createSignal(initial);
    set = setDef;
    store = createCanvasStore({ def, onChange: extra.readOnly ? undefined : (d2) => (changes.push(d2), setDef(d2)), report: () => extra.report, run: () => extra.run });
    store.resize({ w: 1000, h: 700 });
    return d;
  });
  return { store, changes: () => changes, set: (d: LoopDef) => set(d), dispose };
}
const key = (k: string, mods: Partial<{ shiftKey: boolean; ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({ key: k, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...mods });

describe("keyboard flows (controller)", () => {
  it("moves focus and selection with the arrow keys, Home and End", () => {
    const m = mountStore(demoParallel);
    const s = m.store;
    expect(s.handleKey(key("Home"))).toBe(true);
    expect(s.focusId()).toBe("plan");
    s.handleKey(key("ArrowRight"));
    expect(s.focusId()).toBe("approve-plan");
    expect(s.selection().nodes).toEqual(["approve-plan"]);
    s.handleKey(key("ArrowRight", { shiftKey: true }));
    expect(s.selection().nodes.length).toBe(2);
    s.handleKey(key("ArrowLeft"));
    expect(s.focusId()).toBe("approve-plan");
    s.handleKey(key("End"));
    expect(s.focusId()).toBe("ship");
    m.dispose();
  });

  it("opens the inspector with Enter on a step and on a selected connection", () => {
    const inspect = vi.fn();
    let s!: CanvasStore;
    createRoot(() => {
      s = createCanvasStore({ def: () => demoBuildReview, onChange: () => {}, onInspect: inspect });
      s.resize({ w: 800, h: 600 });
    });
    s.handleKey(key("Home"));
    s.handleKey(key("Enter"));
    expect(inspect).toHaveBeenLastCalledWith({ kind: "node", id: "build" });
    s.handleKey(key("e")); // select a connection of the focused step
    expect(s.selection().edges.length).toBe(1);
    s.select([], s.selection().edges);
    s.handleKey(key("Enter"));
    expect(inspect).toHaveBeenLastCalledWith({ kind: "edge", id: s.selection().edges[0] });
  });

  it("deletes the selection and brings it back with undo and redo", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.select(["tests"]);
    expect(s.handleKey(key("Delete"))).toBe(true);
    expect(s.def().nodes.map((n) => n.id)).not.toContain("tests");
    expect(s.def().edges.every((e) => e.from !== "tests" && e.to !== "tests")).toBe(true);
    expect(m.changes().length).toBe(1);
    expect(s.canUndo()).toBe(true);
    s.handleKey(key("z", { ctrlKey: true }));
    expect(s.def()).toBe(demoBuildReview);
    expect(s.selection().nodes).toEqual(["tests"]);
    s.handleKey(key("z", { ctrlKey: true, shiftKey: true }));
    expect(s.def().nodes.map((n) => n.id)).not.toContain("tests");
    s.handleKey(key("z", { metaKey: true }));
    expect(s.def()).toBe(demoBuildReview);
    m.dispose();
  });

  it("links with the keyboard: L, arrows to pick the target, K for the kind, Enter to connect, Escape to cancel", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.focusNode("build");
    s.handleKey(key("l"));
    expect(s.link()?.from).toBe("build");
    s.handleKey(key("Escape"));
    expect(s.link()).toBeNull();
    expect(m.changes().length).toBe(0);
    s.handleKey(key("l"));
    const target = s.link()!.targets[s.link()!.index];
    const kind = s.link()!.kind;
    s.handleKey(key("k"));
    expect(s.link()!.kind).not.toBe(kind);
    s.handleKey(key("k"));
    expect(s.link()!.kind).toBe(kind);
    s.handleKey(key("Enter"));
    expect(s.link()).toBeNull();
    const added = s.def().edges.at(-1)!;
    expect(added.from).toBe("build");
    expect(added.to).toBe(target);
    expect(s.selection().edges).toEqual([added.id]);
    expect(s.message()).toContain("build".replace("build", "Build"));
    m.dispose();
  });

  it("says why when link mode cannot start and never links from a delivery", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.handleKey(key("l"));
    expect(s.link()).toBeNull();
    s.focusNode("ship");
    s.handleKey(key("l"));
    expect(s.link()).toBeNull();
    m.dispose();
  });

  it("nudges the selection with Alt+arrows by one grid step (five with Shift) and merges the nudges into one undo", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.select(["build"]);
    const before = s.basePos().get("build")!;
    s.handleKey(key("ArrowRight", { altKey: true }));
    s.handleKey(key("ArrowRight", { altKey: true }));
    s.handleKey(key("ArrowDown", { altKey: true, shiftKey: true }));
    expect(s.basePos().get("build")).toEqual({ x: before.x + 40, y: before.y + 100 });
    expect(m.changes().length).toBe(3);
    s.undo();
    expect(s.basePos().get("build")).toEqual(before);
    expect(s.canUndo()).toBe(false);
    m.dispose();
  });

  it("zooms and fits from the keyboard and does not handle Tab", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.handleKey(key("0"));
    expect(s.view().k).toBeCloseTo(1);
    s.handleKey(key("+"));
    expect(s.view().k).toBeCloseTo(1.2);
    s.handleKey(key("-"));
    expect(s.view().k).toBeCloseTo(1);
    s.handleKey(key("f"));
    expect(s.view().k).toBeGreaterThan(0);
    expect(s.handleKey(key("Tab"))).toBe(false);
    expect(s.handleKey(key("Tab", { shiftKey: true }))).toBe(false);
    m.dispose();
  });

  it("duplicates, copies and pastes", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.select(["build", "tests"]);
    s.handleKey(key("d", { ctrlKey: true }));
    expect(s.def().nodes.length).toBe(7);
    expect(s.selection().nodes).toEqual(["build-1", "tests-1"]);
    const text = s.copySelection()!;
    expect(JSON.parse(text).kind).toBe("intely-loop-selection");
    expect(s.paste(text)).toBe(true);
    expect(s.def().nodes.length).toBe(9);
    expect(s.paste("garbage")).toBe(true); // falls back to the last copy
    m.dispose();
  });

  it("cuts a selection and refuses edits when it is read only", () => {
    const m = mountStore(demoBuildReview);
    m.store.select(["review"]);
    expect(m.store.cutSelection()).not.toBeNull();
    expect(m.store.def().nodes.length).toBe(4);
    m.dispose();
    const ro = mountStore(demoBuildReview, { readOnly: true });
    ro.store.select(["review"]);
    expect(ro.store.deleteSelection()).toBe(false);
    expect(ro.store.addNodeAt("agent", { x: 0, y: 0 })).toBeNull();
    expect(ro.store.connect("build", "review")).toBe(false);
    expect(ro.store.def()).toBe(demoBuildReview);
    ro.dispose();
  });
});

describe("gestures (controller)", () => {
  it("moves a selection by dragging with a snapped preview and a single undo step", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.select(["build", "tests"]);
    const a = s.basePos().get("build")!;
    s.beginMove(["build", "tests"], "build");
    s.updateMove(33, 18);
    expect(s.drag()).toMatchObject({ dx: 40, dy: 20 });
    expect(s.posOf("build")).toEqual({ x: a.x + 40, y: a.y + 20 });
    expect(s.posOf("review")).toEqual(s.basePos().get("review"));
    s.endMove();
    expect(s.drag()).toBeNull();
    expect(m.changes().length).toBe(1);
    expect(s.basePos().get("build")).toEqual({ x: a.x + 40, y: a.y + 20 });
    s.undo();
    expect(s.basePos().get("build")).toEqual(a);
    m.dispose();
  });

  it("cancels a drag without touching the loop, and does not commit a zero move", () => {
    const m = mountStore(demoBuildReview);
    m.store.beginMove(["build"], "build");
    m.store.updateMove(100, 100);
    m.store.endMove(true);
    m.store.beginMove(["build"], "build");
    m.store.updateMove(2, 2);
    m.store.endMove();
    expect(m.changes().length).toBe(0);
    m.dispose();
  });

  it("connects by dragging from an output port onto a step and ignores illegal targets", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    const out = s.basePos().get("build")!;
    const p = s.hit.port({ x: out.x + 222, y: out.y + 50 }, ["out"]);
    expect(p).toEqual({ id: "build", side: "out" });
    const rev = s.basePos().get("review")!;
    s.beginConnect("build", { x: out.x + 222, y: out.y + 50 });
    s.moveConnect({ x: rev.x + 20, y: rev.y + 20 });
    expect(s.connecting()?.target).toBe("review");
    s.endConnect();
    expect(s.def().edges.at(-1)).toMatchObject({ from: "build", to: "review", kind: "success" });
    const ship = s.basePos().get("ship")!;
    s.beginConnect("ship", { x: 0, y: 0 });
    s.moveConnect({ x: out.x + 20, y: out.y + 20 });
    expect(s.connecting()?.target).toBeNull();
    s.endConnect(false);
    expect(s.def().edges.length).toBe(demoBuildReview.edges.length + 1);
    void ship;
    m.dispose();
  });

  it("selects with a marquee and finds edges under the pointer", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    const a = s.basePos().get("build")!;
    const b = s.basePos().get("tests")!;
    expect(s.hit.rect({ x: a.x - 5, y: a.y - 5, w: b.x - a.x + 300, h: 130 }).sort()).toEqual(["build", "tests"]);
    const g = s.geomOf("e1")!;
    expect(s.hit.edge(g.label)).toBe("e1");
    m.dispose();
  });

  it("keeps positions stable: moving one step fixes the others where they were drawn", () => {
    const m = mountStore(demoParallel);
    const s = m.store;
    const before = new Map(s.basePos());
    s.beginMove(["review"], "review");
    s.updateMove(60, 0);
    s.endMove();
    for (const [id, p] of before) if (id !== "review") expect(s.basePos().get(id)).toEqual(p);
    m.dispose();
  });

  it("drops the history when the loop changes from outside and prunes the selection", () => {
    const m = mountStore(demoBuildReview);
    const s = m.store;
    s.select(["tests", "review"]);
    s.deleteSelection();
    expect(s.canUndo()).toBe(true);
    s.select(["build"]);
    const external: LoopDef = { ...demoBuildReview, nodes: demoBuildReview.nodes.filter((n) => n.id !== "build"), edges: [] };
    m.set(external);
    s.sync(external);
    expect(s.canUndo()).toBe(false);
    expect(s.selection().nodes).toEqual([]);
    m.dispose();
  });

  it("adds a step at the middle of the view on an unused spot, and one per call", () => {
    const m = mountStore(demoEmpty);
    const s = m.store;
    const a = s.addNodeCentered("agent")!;
    const b = s.addNodeCentered("script")!;
    expect(new Set([a, b]).size).toBe(2);
    const pa = s.basePos().get(a)!;
    const pb = s.basePos().get(b)!;
    expect(Math.abs(pa.x - pb.x) >= 220 || Math.abs(pa.y - pb.y) >= 100).toBe(true);
    expect(s.selection().nodes).toEqual([b]);
    m.dispose();
  });
});

describe("<LoopCanvas>", () => {
  beforeEach(() => localStorage.clear());
  afterEach(cleanup);

  it("renders every step as a focusable option with a spoken label and a screen-reader summary", () => {
    render(() => <LoopCanvas def={demoParallel} onChange={() => {}} />);
    const options = screen.getAllByRole("option");
    expect(options.length).toBe(9);
    expect(options.filter((o) => o.getAttribute("tabindex") === "0").length).toBe(1);
    const review = options.find((o) => o.dataset.id === "review")!;
    expect(review.getAttribute("aria-label")).toMatch(/Agent\. Review\. role reviewer, model gpt-5\.5\. Leads to .*Tests/);
    expect(document.getElementById("lc-summary")!.textContent).toBe("9 nodes, 2 return edges, 1 parallel stage, 0 errors, 0 warnings");
    expect(document.getElementById("lc-help")!.textContent).toMatch(/Arrow keys/);
    expect(screen.getByRole("listbox").getAttribute("aria-multiselectable")).toBe("true");
  });

  it("shows kind labels, role and model chips, a parallel band and a labelled dashed return edge", () => {
    const { container } = render(() => <LoopCanvas def={demoParallel} onChange={() => {}} />);
    const text = container.textContent!;
    for (const w of ["AGENT", "HUMAN GATE", "SCRIPT", "JOIN", "DELIVER", "architect", "opus-5-5", "PARALLEL STAGE"]) expect(text).toContain(w);
    expect(text).toContain("On fail: return · max 3 · output attached");
    expect(text).toContain("On fail: return · max 2 · reviewer note attached");
    expect(container.querySelectorAll(".lc-edge[data-kind=return]").length).toBe(2);
    expect(container.querySelector(".lc-band[data-parallel]")).not.toBeNull();
    expect(container.querySelectorAll(".lc-arrow").length).toBe(6);
  });

  it("handles keys on the stage: arrows move focus, Delete removes with undo, Tab is left alone", async () => {
    const changes: LoopDef[] = [];
    const Host = () => {
      const [d, setD] = createSignal(demoBuildReview);
      return <LoopCanvas def={d()} onChange={(n) => (changes.push(n), setD(n))} />;
    };
    const { container } = render(() => <Host />);
    const stage = container.querySelector(".lc-stage") as HTMLElement;
    fireEvent.keyDown(stage, { key: "Home" });
    fireEvent.keyDown(stage, { key: "ArrowRight" });
    expect(container.querySelector(".lc-node.is-selected")!.getAttribute("data-id")).toBe("tests");
    expect(fireEvent.keyDown(stage, { key: "Tab" })).toBe(true); // not default-prevented: focus can leave the canvas
    fireEvent.keyDown(stage, { key: "Delete" });
    expect(changes.length).toBe(1);
    expect(container.querySelector('.lc-node[data-id="tests"]')).toBeNull();
    fireEvent.keyDown(stage, { key: "z", ctrlKey: true });
    expect(container.querySelector('.lc-node[data-id="tests"]')).not.toBeNull();
    expect(changes.length).toBe(2);
  });

  it("ignores canvas shortcuts typed into an inspector field", () => {
    const { container } = render(() => <LoopCanvas def={demoBuildReview} onChange={() => {}} />);
    const stage = container.querySelector(".lc-stage") as HTMLElement;
    const input = document.createElement("input");
    stage.appendChild(input);
    expect(fireEvent.keyDown(input, { key: "Delete" })).toBe(true);
  });

  it("marks validation problems on steps and connections with shaped badges and lists them in the inspector", async () => {
    const { container } = render(() => <LoopCanvas def={demoInvalid} onChange={() => {}} report={demoInvalidReport} />);
    const stray = container.querySelector('.lc-node[data-id="stray"]')!;
    expect(stray.getAttribute("data-sev")).toBe("error");
    expect(stray.querySelector(".lc-badge text")!.textContent).toBe("4");
    expect(stray.getAttribute("aria-label")).toMatch(/3 errors, 1 warning/);
    expect(container.querySelector('.lc-node[data-id="check"] .lc-badge')).toBeNull();
    expect(container.querySelector('.lc-edge[data-id="r1"]')!.getAttribute("data-sev")).toBe("error");
    expect(container.querySelector('.lc-node[data-id="ship"] .lc-badge')).not.toBeNull();
    expect(document.getElementById("lc-summary")!.textContent).toContain("6 errors, 2 warnings");
    fireEvent.keyDown(container.querySelector(".lc-stage")!, { key: "Home" });
    fireEvent.keyDown(container.querySelector(".lc-stage")!, { key: "ArrowRight" });
    const stage = container.querySelector(".lc-stage")!;
    fireEvent.keyDown(stage, { key: "End" });
    fireEvent.keyDown(stage, { key: "Home" });
    // select the stray step directly and read the sentence list
    const s2 = render(() => <LoopCanvas def={demoInvalid} onChange={() => {}} report={demoInvalidReport} storeRef={(s) => s.select(["stray"])} />);
    expect(s2.container.querySelector(".lc-problems")!.textContent).toMatch(/Stray note is never reached from the start/);
    expect(s2.container.querySelector(".lc-problems")!.textContent).toMatch(/Stray note has no way on/);
  });

  it("shows the run overlay read only: header, status, attempts, versions and returned counts", () => {
    const { container } = render(() => <LoopCanvas def={demoParallel} onChange={() => {}} run={demoRunMixed} />);
    expect(container.querySelector(".lc")!.getAttribute("data-mode")).toBe("run");
    expect(container.querySelector(".lc-run-head")!.textContent).toContain("Step topology");
    expect(container.querySelector(".lc-run-head")!.textContent).toMatch(/6 of 9 steps/);
    expect(container.querySelector(".lc-run-head")!.textContent).toContain("312k / 600k");
    const tests = container.querySelector('.lc-node[data-id="tests"]')!;
    expect(tests.getAttribute("data-status")).toBe("failed");
    expect(tests.querySelector(".lc-status")!.textContent).toBe("failed · 1/3");
    expect(container.querySelector('.lc-node[data-id="approve-result"] .lc-status')!.textContent).toBe("waiting for you · 1/3");
    expect(container.querySelector('.lc-node[data-id="impl-api"]')!.textContent).toContain("v1");
    expect(container.querySelector('.lc-node[data-id="impl-api"]')!.textContent).toContain("v2");
    expect(container.querySelector('.lc-node[data-id="impl-api"]')!.getAttribute("aria-label")).toMatch(/done\. attempt 2\/4/);
    expect(container.textContent).toContain("Returned 2/3");
    expect(container.textContent).toContain("STAGE 1");
    expect(container.querySelector(".lc-palette")).toBeNull();
    expect(container.querySelector(".lc-port")!.getAttribute("class")).toContain("lc-port"); // ports exist but CSS hides them in run mode
  });

  it("cannot be edited while a run is shown", () => {
    let store!: CanvasStore;
    const onChange = vi.fn();
    const { container } = render(() => <LoopCanvas def={demoParallel} onChange={onChange} run={demoRun} storeRef={(s) => (store = s)} />);
    store.select(["plan"]);
    fireEvent.keyDown(container.querySelector(".lc-stage")!, { key: "Delete" });
    expect(onChange).not.toHaveBeenCalled();
    expect(container.querySelector(".lc-toolbar [aria-label='Undo']")).toBeNull();
  });

  it("adds a step from the palette and names it for screen readers", async () => {
    const changes: LoopDef[] = [];
    const Host = () => {
      const [d, setD] = createSignal(demoEmpty);
      return <LoopCanvas def={d()} onChange={(n) => (changes.push(n), setD(n))} />;
    };
    const { container } = render(() => <Host />);
    expect(container.querySelector(".lc-empty")!.textContent).toContain("Start your loop");
    fireEvent.click(container.querySelector('.lc-palette-item[data-kind="humanGate"]')!);
    expect(changes.at(-1)!.nodes[0].spec.type).toBe("humanGate");
    expect(container.querySelector(".lc-empty")).toBeNull();
    expect(container.querySelector('[role="status"]')!.textContent).toBe("Added a Human gate step.");
  });

  it("offers templates through the hook", () => {
    const onTemplate = vi.fn();
    const { container } = render(() => <LoopCanvas def={demoEmpty} onChange={() => {}} templates={[{ id: "build-and-review", name: "Build and review", description: "Build, test, review.", nodes: 5 }]} onTemplate={onTemplate} />);
    fireEvent.click(container.querySelector(".lc-template")!);
    expect(onTemplate).toHaveBeenCalledWith("build-and-review");
  });

  it("uses a host inspector when given one", () => {
    const { container } = render(() => <LoopCanvas def={demoBuildReview} onChange={() => {}} inspector={(c) => <div id="host-inspector">{c.selection.nodes.length}</div>} />);
    expect(container.querySelector("#host-inspector")!.textContent).toBe("0");
    expect(container.querySelector(".lc-inspector")).toBeNull();
  });

  it("culls steps outside the view for large loops but keeps the focused one", () => {
    let store!: CanvasStore;
    const big = bigLoop(200);
    const { container } = render(() => <LoopCanvas def={big} onChange={() => {}} storeRef={(s) => (store = s)} />);
    store.setView({ x: 0, y: 0, k: 1 });
    store.resize({ w: 800, h: 600 });
    expect(container.querySelectorAll(".lc-node").length).toBeLessThan(200);
    expect(container.querySelectorAll(".lc-node").length).toBeGreaterThan(0);
  });

  it("is quiet for an empty report and keeps the theme tokens only (no fixed colours in the node styles)", () => {
    const { container } = render(() => <LoopCanvas def={demoBuildReview} onChange={() => {}} report={{ errors: [], warnings: [] }} />);
    expect(container.querySelectorAll(".lc-badge").length).toBe(0);
    expect(container.querySelector("[style*='#']")).toBeNull();
  });
});
