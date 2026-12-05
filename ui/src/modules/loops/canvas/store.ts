// The canvas controller. It owns what the loop file must not hold (selection, viewport, drag preview, link mode, undo
// history) and edits the loop only through ops.ts, handing every new LoopDef to `onChange`. The loop itself is controlled
// by the parent: when it changes from outside (the step list, a template) the undo history is dropped, because its
// snapshots would overwrite that edit.
import { createMemo, createSignal, getOwner, runWithOwner, type Accessor } from "solid-js";
import type { EdgeKind, LoopDef, Report, RunState } from "../../../bindings/loops";
import { t, type MessageKey } from "../../../i18n";
import { GRID, NODE_H, NODE_W, snap, snapPt, type Pt, type Rect } from "./geometry";
import { forwardGeom, returnGeom, returnLanes, type EdgeGeom } from "./edges";
import { hitEdge, hitNode, hitPort, nodesInRect, type PortHit } from "./hit";
import { History, type Command, type Selection } from "./history";
import { buildIssueMap, type IssueMap } from "./issues";
import { boundsOf, resolvePositions } from "./layout";
import { indexOf, nodeTitle, stagesOf, type NodeKind } from "./model";
import { linkCycleKind, linkMove, neighbour, readingOrder, startLink, type Dir, type LinkState } from "./nav";
import { addEdge, addNode, arrange, clipFromText, clipToText, copyItems, moveNodes, pasteClip, removeItems, setEdgeKind, setMaxAttempts, updateNode, duplicateItems, type Clip } from "./ops";
import { buildOverlay, type RunOverlay } from "./overlay";
import { legalKinds } from "./rules";
import { centerOn, fit, panBy, toWorld, visibleWorld, wheelView, zoomAt, ZOOM_STEP, type Size, type View } from "./viewport";
import { miniModel } from "./minimapModel";

export interface CanvasOptions {
  def: Accessor<LoopDef>;
  /** Called with every edit. Omitted or `readOnly`: the canvas cannot edit. */
  onChange?: (def: LoopDef) => void;
  report?: Accessor<Report | null | undefined>;
  run?: Accessor<RunState | null | undefined>;
  /** Enter on a step or edge: open the inspector. */
  onInspect?: (target: { kind: "node" | "edge"; id: string }) => void;
}

export interface DragState {
  ids: ReadonlySet<string>;
  dx: number;
  dy: number;
}
export interface Connecting {
  from: string;
  /** World point of the pointer. */
  to: Pt;
  /** Step under the pointer that would accept the link. */
  target: string | null;
}

const NUDGE = GRID;
const empty: Selection = { nodes: [], edges: [] };

export function createCanvasStore(opts: CanvasOptions) {
  const owner = getOwner();
  const history = new History();
  const [version, bump] = createSignal(0);
  const [def, setDef] = createSignal<LoopDef>(opts.def());
  const [selection, setSelection] = createSignal<Selection>(empty);
  const [focusId, setFocusId] = createSignal<string | null>(null);
  const [view, setView] = createSignal<View>({ x: 40, y: 40, k: 1 });
  const [size, setSize] = createSignal<Size>({ w: 0, h: 0 });
  const [drag, setDrag] = createSignal<DragState | null>(null);
  const [marquee, setMarquee] = createSignal<Rect | null>(null);
  const [connecting, setConnecting] = createSignal<Connecting | null>(null);
  const [link, setLink] = createSignal<LinkState | null>(null);
  const [message, setMessage] = createSignal("");
  const [snapOn, setSnapOn] = createSignal(true);
  let lastEmitted: LoopDef = opts.def();
  let memClip: Clip | null = null;
  let pasteCount = 0;
  let fitted = false;

  const readOnly = () => !opts.onChange || !!opts.run?.();
  const say = (m: string): void => void setMessage(m);

  // ---- derived -----------------------------------------------------------------------------------------------------
  const basePos = createMemo(() => resolvePositions(def()));
  const order = createMemo(() => def().nodes.map((n) => n.id));
  const index = createMemo(() => indexOf(def()));
  const issues = createMemo<IssueMap>(() => buildIssueMap(opts.report?.()));
  const overlay = createMemo<RunOverlay | null>(() => {
    const r = opts.run?.();
    return r ? buildOverlay(def(), r) : null;
  });
  const titleOf = (id: string) => {
    const n = index().nodes.get(id);
    return n ? nodeTitle(n) : id;
  };
  const stages = createMemo(() => stagesOf(index()));

  const offsets = new Map<string, Accessor<Pt | null>>();
  /** The drag offset of one step; changes only while that step is being dragged. */
  const offsetOf = (id: string): Accessor<Pt | null> => {
    let m = offsets.get(id);
    if (!m) {
      m = runWithOwner(owner, () =>
        createMemo<Pt | null>(
          () => {
            const d = drag();
            return d && d.ids.has(id) ? { x: d.dx, y: d.dy } : null;
          },
          null,
          { equals: (a, b) => (a === null ? b === null : b !== null && a.x === b.x && a.y === b.y) },
        ),
      )!;
      offsets.set(id, m);
    }
    return m;
  };
  const posOf = (id: string): Pt | undefined => {
    const p = basePos().get(id);
    if (!p) return undefined;
    const o = offsetOf(id)();
    return o ? { x: p.x + o.x, y: p.y + o.y } : p;
  };
  /** All drawn positions including the drag preview (for hit-testing, bands and the minimap). */
  const livePos = createMemo(() => {
    const d = drag();
    const base = basePos();
    if (!d) return base;
    const m = new Map(base);
    for (const id of d.ids) {
      const p = base.get(id);
      if (p) m.set(id, { x: p.x + d.dx, y: p.y + d.dy });
    }
    return m;
  });
  const lanes = createMemo(() => returnLanes(def(), basePos()));
  const geomOf = (id: string): EdgeGeom | null => {
    const e = index().edges.get(id);
    if (!e) return null;
    const a = posOf(e.from);
    const b = posOf(e.to);
    if (!a || !b) return null;
    const ra = { x: a.x, y: a.y, w: NODE_W, h: NODE_H };
    const rb = { x: b.x, y: b.y, w: NODE_W, h: NODE_H };
    return e.kind === "return" ? returnGeom(id, ra, rb, lanes().get(id) ?? 0) : forwardGeom(id, ra, rb);
  };
  const allGeoms = () => def().edges.map((e) => geomOf(e.id)).filter((g): g is EdgeGeom => !!g);

  const summary = createMemo(() => {
    const d = def();
    const returns = d.edges.filter((e) => e.kind === "return").length;
    const parallel = stages().filter((s) => s.nodes.length > 1).length;
    const i = issues();
    return t("loops.canvas.summary", { nodes: d.nodes.length, edges: d.edges.length, returns, parallel, errors: i.errors, warnings: i.warnings });
  });

  const selNodes = createMemo(() => new Set(selection().nodes));
  const selEdges = createMemo(() => new Set(selection().edges));
  const tone = (id: string) => (selNodes().has(id) ? "selected" : issues().byNode.get(id)?.some((f) => f.severity === "error") ? "error" : issues().byNode.has(id) ? "warning" : "plain") as "selected" | "error" | "warning" | "plain";
  const mini = (box: Size) => miniModel(livePos(), box, view(), size(), (id) => {
    const w = issues().byNode.get(id);
    return w?.some((f) => f.severity === "error") ? "error" : selNodes().has(id) ? "selected" : w ? "warning" : "plain";
  });

  // ---- editing -----------------------------------------------------------------------------------------------------
  function commit(label: string, next: LoopDef | null, selAfter?: Selection, key?: string): boolean {
    if (!next || next === def() || readOnly()) return false;
    const cmd: Command = { label, before: def(), after: next, selBefore: selection(), selAfter: selAfter ?? selection(), key };
    history.push(cmd);
    lastEmitted = next;
    setDef(next);
    if (selAfter) setSelection(selAfter);
    bump(version() + 1);
    opts.onChange?.(next);
    return true;
  }
  const prune = (s: Selection, d: LoopDef): Selection => {
    const ns = new Set(d.nodes.map((n) => n.id));
    const es = new Set(d.edges.map((e) => e.id));
    return { nodes: s.nodes.filter((x) => ns.has(x)), edges: s.edges.filter((x) => es.has(x)) };
  };

  /** Called when the loop prop changes; an outside edit empties the history. */
  function sync(next: LoopDef): void {
    if (next === lastEmitted || next === def()) return;
    history.clear();
    lastEmitted = next;
    setDef(next);
    setSelection((s) => prune(s, next));
    if (focusId() && !next.nodes.some((n) => n.id === focusId())) setFocusId(null);
    bump(version() + 1);
  }

  const undoLabel = () => (version(), history.undoLabel);
  const redoLabel = () => (version(), history.redoLabel);
  const canUndo = () => (version(), history.canUndo && !readOnly());
  const canRedo = () => (version(), history.canRedo && !readOnly());

  function applyHistory(c: Command | null, dir: "undo" | "redo"): void {
    if (!c) return;
    const next = dir === "undo" ? c.before : c.after;
    lastEmitted = next;
    setDef(next);
    setSelection(prune(dir === "undo" ? c.selBefore : c.selAfter, next));
    bump(version() + 1);
    opts.onChange?.(next);
    say(t(dir === "undo" ? "loops.canvas.say.undone" : "loops.canvas.say.redone", { label: c.label }));
  }
  const undo = () => !readOnly() && applyHistory(history.undo(), "undo");
  const redo = () => !readOnly() && applyHistory(history.redo(), "redo");

  // ---- selection ---------------------------------------------------------------------------------------------------
  function select(nodes: string[], edges: string[] = [], additive = false): void {
    setSelection(additive ? { nodes: [...new Set([...selection().nodes, ...nodes])], edges: [...new Set([...selection().edges, ...edges])] } : { nodes, edges });
  }
  function toggleNode(id: string): void {
    const s = selection();
    setSelection({ nodes: s.nodes.includes(id) ? s.nodes.filter((x) => x !== id) : [...s.nodes, id], edges: s.edges });
  }
  const clearSelection = () => setSelection(empty);
  const selectAll = () => select(def().nodes.map((n) => n.id), def().edges.map((e) => e.id));

  // ---- commands ----------------------------------------------------------------------------------------------------
  function addNodeAt(kind: NodeKind, at: Pt): string | null {
    if (readOnly()) return null;
    const r = addNode(def(), kind, at);
    if (!r) return say(t("loops.canvas.say.full")), null;
    commit(t("loops.canvas.cmd.add"), r.def, { nodes: [r.id], edges: [] });
    setFocusId(r.id);
    say(t("loops.canvas.say.added", { kind: t(`loops.canvas.kind.${kind}` as MessageKey) }));
    return r.id;
  }
  /** Adds at the middle of the screen, nudged until the spot is free (palette click and keyboard). */
  function addNodeCentered(kind: NodeKind): string | null {
    if (readOnly()) return null;
    const c = toWorld(view(), { x: size().w / 2, y: size().h / 2 });
    let p = snapPt({ x: c.x - NODE_W / 2, y: c.y - NODE_H / 2 });
    const taken = [...basePos().values()];
    for (let i = 0; i < 60 && taken.some((q) => Math.abs(q.x - p.x) < NODE_W && Math.abs(q.y - p.y) < NODE_H); i++) p = { x: p.x + NODE_W / 2, y: p.y + GRID * 2 };
    return addNodeAt(kind, p);
  }

  function connect(from: string, to: string, kind?: EdgeKind): boolean {
    if (readOnly()) return false;
    const r = addEdge(def(), from, to, kind);
    if (!r) return say(t("loops.canvas.say.cannotLink", { from: titleOf(from), to: titleOf(to) })), false;
    const e = r.def.edges.find((x) => x.id === r.id)!;
    commit(t("loops.canvas.cmd.connect"), r.def, { nodes: [], edges: [r.id] });
    say(t("loops.canvas.say.linked", { from: titleOf(from), to: titleOf(to), kind: t(`loops.canvas.edge.${e.kind}` as MessageKey) }));
    return true;
  }

  function deleteSelection(): boolean {
    const s = selection();
    if (readOnly() || (!s.nodes.length && !s.edges.length)) return false;
    const n = s.nodes.length;
    const next = removeItems(def(), new Set(s.nodes), new Set(s.edges));
    if (commit(t("loops.canvas.cmd.delete"), next, empty)) {
      say(t("loops.canvas.say.deleted", { nodes: n, edges: s.edges.length }));
      if (focusId() && s.nodes.includes(focusId()!)) setFocusId(null);
      return true;
    }
    return false;
  }

  function copySelection(): string | null {
    const ids = new Set(selection().nodes);
    if (!ids.size) return null;
    memClip = copyItems(def(), ids);
    pasteCount = 0;
    say(t("loops.canvas.say.copied", { n: ids.size }));
    return clipToText(memClip);
  }
  function cutSelection(): string | null {
    const text = copySelection();
    if (text) deleteSelection();
    return text;
  }
  /** Pastes clipboard text (or the last copy). */
  function paste(text?: string, at?: Pt): boolean {
    const clip = (text ? clipFromText(text) : null) ?? memClip;
    if (!clip || readOnly()) return false;
    const step = ++pasteCount * GRID * 2;
    const r = pasteClip(def(), clip, { x: step, y: step }, at);
    if (!r) return say(t("loops.canvas.say.full")), false;
    commit(t("loops.canvas.cmd.paste"), r.def, { nodes: r.ids, edges: [] });
    say(t("loops.canvas.say.pasted", { n: r.ids.length }));
    return true;
  }
  function duplicateSelection(): boolean {
    const ids = new Set(selection().nodes);
    if (!ids.size || readOnly()) return false;
    const r = duplicateItems(def(), ids);
    if (!r) return say(t("loops.canvas.say.full")), false;
    commit(t("loops.canvas.cmd.duplicate"), r.def, { nodes: r.ids, edges: [] });
    say(t("loops.canvas.say.pasted", { n: r.ids.length }));
    return true;
  }

  function nudge(dx: number, dy: number): boolean {
    const ids = new Set(selection().nodes);
    if (!ids.size || readOnly()) return false;
    return commit(t("loops.canvas.cmd.move"), moveNodes(def(), ids, dx, dy), undefined, "nudge");
  }

  function relayout(keepManual: boolean): void {
    const sel = new Set(selection().nodes);
    const next = arrange(def(), keepManual, keepManual && sel.size ? sel : undefined);
    if (commit(t(keepManual ? "loops.canvas.cmd.arrange" : "loops.canvas.cmd.reset"), next)) fitAll();
  }

  function editNode(id: string, patch: Parameters<typeof updateNode>[2], key?: string): void {
    commit(t("loops.canvas.cmd.edit"), updateNode(def(), id, patch), undefined, key ?? `edit:${id}`);
  }
  function editEdgeKind(id: string, kind: EdgeKind): boolean {
    const next = setEdgeKind(def(), id, kind);
    return commit(t("loops.canvas.cmd.edit"), next);
  }
  function editAttempts(id: string, n: number): void {
    commit(t("loops.canvas.cmd.edit"), setMaxAttempts(def(), id, n), undefined, `attempts:${id}`);
  }

  // ---- drag --------------------------------------------------------------------------------------------------------
  let dragAnchor: Pt | null = null;
  function beginMove(ids: string[], anchor: string): void {
    if (readOnly()) return;
    dragAnchor = basePos().get(anchor) ?? null;
    setDrag({ ids: new Set(ids), dx: 0, dy: 0 });
  }
  /** `dx, dy`: world distance since the pointer went down. The preview snaps like the final move will. */
  function updateMove(dx: number, dy: number, snapGrid = snapOn()): void {
    const d = drag();
    if (!d || !dragAnchor) return;
    const sx = snapGrid ? snap(dragAnchor.x + dx) - dragAnchor.x : dx;
    const sy = snapGrid ? snap(dragAnchor.y + dy) - dragAnchor.y : dy;
    if (sx !== d.dx || sy !== d.dy) setDrag({ ids: d.ids, dx: sx, dy: sy });
  }
  function endMove(cancel = false): void {
    const d = drag();
    setDrag(null);
    dragAnchor = null;
    if (!d || cancel || (d.dx === 0 && d.dy === 0)) return;
    commit(t("loops.canvas.cmd.move"), moveNodes(def(), d.ids, d.dx, d.dy, snapOn() ? GRID : 1));
    say(t("loops.canvas.say.moved", { n: d.ids.size }));
  }

  // ---- viewport ----------------------------------------------------------------------------------------------------
  function fitAll(readable = false): void {
    setView(fit(boundsOf(basePos()), size(), 56, 1.1, readable ? 0.6 : 0));
  }
  function fitSelection(): void {
    const ids = selection().nodes;
    const sub = new Map([...basePos()].filter(([id]) => ids.includes(id)));
    setView(fit(boundsOf(sub.size ? sub : basePos()), size()));
  }
  const zoomCentered = (factor: number) => setView(zoomAt(view(), { x: size().w / 2, y: size().h / 2 }, factor));
  const resetZoom = () => setView(zoomAt(view(), { x: size().w / 2, y: size().h / 2 }, 1 / view().k));
  function resize(s: Size): void {
    setSize(s);
    if (!fitted && s.w > 0 && s.h > 0) {
      fitted = true;
      fitAll(true); // the first view stays readable; the Fit button shows everything
    }
  }
  const wheel = (e: Parameters<typeof wheelView>[1], at: Pt) => setView(wheelView(view(), e, at));
  function revealNode(id: string): void {
    const p = basePos().get(id);
    if (!p) return;
    const vis = visibleWorld(view(), size());
    const margin = 40;
    if (p.x < vis.x + margin || p.y < vis.y + margin || p.x + NODE_W > vis.x + vis.w - margin || p.y + NODE_H > vis.y + vis.h - margin) setView(centerOn(view(), { x: p.x + NODE_W / 2, y: p.y + NODE_H / 2 }, size()));
  }

  // ---- hit-testing for the pointer ---------------------------------------------------------------------------------
  const hit = {
    node: (p: Pt) => hitNode(livePos(), p, order()),
    port: (p: Pt, sides?: ("in" | "out")[]): PortHit | null => hitPort(livePos(), p, order(), sides),
    edge: (p: Pt) => hitEdge(allGeoms(), p, 6 / view().k),
    rect: (r: Rect, contain = false) => nodesInRect(livePos(), r, contain),
  };

  // ---- connecting by dragging from a port --------------------------------------------------------------------------
  function beginConnect(from: string, to: Pt): void {
    if (readOnly()) return;
    setConnecting({ from, to, target: null });
  }
  function moveConnect(p: Pt): void {
    const c = connecting();
    if (!c) return;
    const target = hit.node(p) ?? hit.port(p, ["in"])?.id ?? null;
    setConnecting({ from: c.from, to: p, target: target && legalKinds(index(), c.from, target).length ? target : null });
  }
  function endConnect(commitIt = true): void {
    const c = connecting();
    setConnecting(null);
    if (!c || !commitIt) return;
    const target = hit.node(c.to) ?? hit.port(c.to, ["in"])?.id;
    if (target) connect(c.from, target);
  }

  // ---- focus & keyboard --------------------------------------------------------------------------------------------
  function focusNode(id: string | null, extend = false): void {
    setFocusId(id);
    if (id) {
      if (extend) select([id], [], true);
      else select([id]);
      revealNode(id);
      const n = index().nodes.get(id);
      if (n) say(nodeLabel(id));
    }
  }
  function nodeLabel(id: string): string {
    const n = index().nodes.get(id);
    if (!n) return "";
    const flags = issues().byNode.get(id) ?? [];
    const parts = [t(`loops.canvas.kind.${n.spec.type}` as MessageKey), nodeTitle(n)];
    if (n.spec.type === "agent") parts.push(t("loops.canvas.a11y.agent", { role: n.spec.role, model: n.spec.model }));
    const o = overlay()?.nodes.get(id);
    if (o) parts.push(t(`loops.canvas.run.${o.display}` as MessageKey), t("loops.canvas.run.attempt", { n: o.attempt, m: o.maxAttempts }));
    const outs = (index().touching.get(id) ?? []).filter((e) => e.from === id);
    if (outs.length) parts.push(t("loops.canvas.a11y.out", { list: outs.map((e) => `${titleOf(e.to)} (${t(`loops.canvas.edge.${e.kind}` as MessageKey)})`).join(", ") }));
    const errs = flags.filter((f) => f.severity === "error").length;
    if (flags.length) parts.push(t("loops.canvas.a11y.issues", { errors: errs, warnings: flags.length - errs }));
    return parts.join(". ");
  }

  function cycleEdge(back: boolean): void {
    const id = focusId() ?? selection().nodes[0];
    if (!id) return;
    const es = (index().touching.get(id) ?? []).slice();
    if (!es.length) return;
    const cur = selection().edges[0];
    const i = es.findIndex((e) => e.id === cur);
    const e = es[(i + (back ? -1 : 1) + es.length) % es.length];
    select([], [e.id]);
    const a = titleOf(e.from);
    const b = titleOf(e.to);
    say(t("loops.canvas.a11y.edge", { kind: t(`loops.canvas.edge.${e.kind}` as MessageKey), from: a, to: b }));
  }

  function startLinkMode(): void {
    if (readOnly()) return;
    const from = focusId() ?? selection().nodes[0];
    if (!from) return say(t("loops.canvas.say.pickFirst"));
    const s = startLink(def(), from, basePos());
    if (!s) return say(t("loops.canvas.say.nothingToLink"));
    setLink(s);
    sayLink(s);
  }
  function sayLink(s: LinkState): void {
    say(t("loops.canvas.say.linking", { from: titleOf(s.from), to: titleOf(s.targets[s.index]), kind: t(`loops.canvas.edge.${s.kind}` as MessageKey), i: s.index + 1, n: s.targets.length }));
  }
  function confirmLink(): void {
    const s = link();
    setLink(null);
    if (s) connect(s.from, s.targets[s.index], s.kind);
  }

  /** The keyboard map. Returns true when the key was used (the caller then calls preventDefault). Never handles Tab. */
  function handleKey(e: Pick<KeyboardEvent, "key" | "shiftKey" | "ctrlKey" | "metaKey" | "altKey">): boolean {
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    const l = link();
    if (l) {
      if (key === "Escape") return setLink(null), say(t("loops.canvas.say.linkCancelled")), true;
      if (key === "Enter") return confirmLink(), true;
      if (key === "ArrowRight" || key === "ArrowDown") return setLink(linkMove(def(), l, 1)), sayLink(link()!), true;
      if (key === "ArrowLeft" || key === "ArrowUp") return setLink(linkMove(def(), l, -1)), sayLink(link()!), true;
      if (key === "k") return setLink(linkCycleKind(def(), l)), sayLink(link()!), true;
      return false;
    }
    if (mod) {
      if (key === "z") return e.shiftKey ? redo() : undo(), true;
      if (key === "y") return redo(), true;
      if (key === "a") return selectAll(), true;
      if (key === "d") return duplicateSelection(), true;
      return false; // copy, cut and paste arrive as clipboard events
    }
    const arrow: Dir | null = key === "ArrowLeft" ? "left" : key === "ArrowRight" ? "right" : key === "ArrowUp" ? "up" : key === "ArrowDown" ? "down" : null;
    if (arrow) {
      if (e.altKey) {
        const step = e.shiftKey ? NUDGE * 5 : NUDGE;
        return nudge(arrow === "left" ? -step : arrow === "right" ? step : 0, arrow === "up" ? -step : arrow === "down" ? step : 0), true;
      }
      const from = focusId();
      if (!from) {
        const first = readingOrder(basePos())[0];
        if (first) focusNode(first);
        return true;
      }
      const to = neighbour(basePos(), from, arrow);
      if (to) focusNode(to, e.shiftKey);
      return true;
    }
    switch (key) {
      case "Enter": {
        const id = focusId();
        const edge = selection().edges[0];
        if (edge && (!id || selection().nodes.length === 0)) return opts.onInspect?.({ kind: "edge", id: edge }), true;
        if (id) return select([id]), opts.onInspect?.({ kind: "node", id }), true;
        return false;
      }
      case "Delete":
      case "Backspace":
        return deleteSelection() || true;
      case "Escape":
        return clearSelection(), true;
      case "l":
        return startLinkMode(), true;
      case "e":
        return cycleEdge(e.shiftKey), true;
      case "Home":
        return focusNode(readingOrder(basePos())[0] ?? null), true;
      case "End":
        return focusNode(readingOrder(basePos()).at(-1) ?? null), true;
      case "+":
      case "=":
        return zoomCentered(ZOOM_STEP), true;
      case "-":
      case "_":
        return zoomCentered(1 / ZOOM_STEP), true;
      case "0":
        return resetZoom(), true;
      case "f":
        return e.shiftKey ? fitSelection() : fitAll(false), true;
      default:
        return false;
    }
  }

  /** Arrow keys on the empty canvas pan it (nothing focused). */
  const panKeys = (dx: number, dy: number) => setView(panBy(view(), dx, dy));

  return {
    // state
    def, selection, selNodes, selEdges, focusId, view, size, drag, marquee, connecting, link, message, snapOn, version,
    // derived
    basePos, livePos, order, index, issues, overlay, stages, summary, mini, tone, readOnly, nodeLabel, titleOf, posOf, offsetOf, geomOf, allGeoms, lanes,
    undoLabel, redoLabel, canUndo, canRedo,
    // setters used by the view
    setView, setMarquee, setFocusId, setSnapOn, setLink,
    // actions
    sync, commit, select, toggleNode, clearSelection, selectAll, addNodeAt, addNodeCentered, connect, deleteSelection, copySelection, cutSelection, paste, duplicateSelection, nudge, relayout,
    editNode, editEdgeKind, editAttempts, undo, redo, beginMove, updateMove, endMove, fitAll, fitSelection, zoomCentered, resetZoom, resize, wheel, revealNode, hit,
    beginConnect, moveConnect, endConnect, focusNode, startLinkMode, confirmLink, handleKey, panKeys, say,
  };
}

export type CanvasStore = ReturnType<typeof createCanvasStore>;
