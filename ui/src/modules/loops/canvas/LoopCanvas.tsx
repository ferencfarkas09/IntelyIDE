// The loop designer canvas: palette, SVG stage, toolbar, minimap and inspector around one controller (store.ts).
// The loop is controlled: pass `def` and `onChange`. Without `onChange`, or with `run`, the canvas is read only and shows
// the run overlay ("Step topology"). To embed a different inspector, pass `inspector`.
import { For, Show, batch, createEffect, createMemo, createSignal, onCleanup, onMount, untrack, type JSX } from "solid-js";
import type { LoopDef, Report, RunState } from "../../../bindings/loops";
import { t } from "../../../i18n";
import { LiveRegion } from "../../../ui-kit";
import "./canvas.css";
import { Inspector } from "./Inspector";
import { Minimap } from "./Minimap";
import { DRAG_TYPE, Palette, type TemplateItem } from "./Palette";
import { Toolbar } from "./Toolbar";
import { EdgeView } from "./EdgeView";
import { NodeCard } from "./NodeCard";
import { NODE_H, NODE_W, inflate, intersects, rectFrom, snap, union, type Pt, type Rect } from "./geometry";
import { createCanvasStore, type CanvasStore } from "./store";
import { compactNumber, duration } from "./overlay";
import { toWorld, visibleWorld, zoomAt } from "./viewport";

export interface InspectorContext {
  store: CanvasStore;
  selection: { nodes: string[]; edges: string[] };
}

export interface LoopCanvasProps {
  def: LoopDef;
  onChange?: (def: LoopDef) => void;
  /** The backend's validation report for `def` (it is computed by the host: the validator is Rust). */
  report?: Report | null;
  /** A run of this loop: switches the canvas to the read-only "Step topology" view. */
  run?: RunState | null;
  templates?: TemplateItem[];
  onTemplate?: (id: string) => void;
  /** Called when the person asks to inspect something (Enter, double click). */
  onInspect?: (target: { kind: "node" | "edge"; id: string }) => void;
  onOpenStepList?: () => void;
  /** Replaces the built-in inspector. */
  inspector?: (ctx: InspectorContext) => JSX.Element;
  hidePalette?: boolean;
  hideInspector?: boolean;
  class?: string;
  /** Test and tooling hook: receives the controller. */
  storeRef?: (store: CanvasStore) => void;
}

const LOD_ZOOM = 0.5;
const CULL_FROM = 80;

type Gesture =
  | { kind: "pan"; from: Pt; view: { x: number; y: number; k: number } }
  | { kind: "marquee"; a: Pt; additive: boolean }
  | { kind: "move"; id: string; from: Pt; started: boolean; clickSelect: boolean }
  | { kind: "connect" };

export function LoopCanvas(props: LoopCanvasProps): JSX.Element {
  const store = createCanvasStore({
    def: () => props.def,
    onChange: props.onChange ? (d) => props.onChange?.(d) : undefined,
    report: () => props.report,
    run: () => props.run,
    onInspect: (target) => props.onInspect?.(target),
  });
  props.storeRef?.(store);
  const s = store;
  createEffect(() => {
    const next = props.def;
    untrack(() => s.sync(next));
  });

  const [showMini, setShowMini] = createSignal(true);
  const [spaceDown, setSpaceDown] = createSignal(false);
  const [dropHot, setDropHot] = createSignal(false);
  let stage!: HTMLDivElement;
  let svg!: SVGSVGElement;
  let gesture: Gesture | null = null;
  const pointers = new Map<number, Pt>();
  let pinch: { dist: number } | null = null;
  const els = new Map<string, SVGGElement>();

  const runMode = () => !!s.overlay();
  const edit = () => !s.readOnly();

  const screenPt = (e: { clientX: number; clientY: number }): Pt => {
    const r = svg.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };
  const worldPt = (e: { clientX: number; clientY: number }): Pt => toWorld(s.view(), screenPt(e));

  onMount(() => {
    const measure = () => {
      const r = stage.getBoundingClientRect();
      s.resize({ w: r.width, h: r.height });
    };
    measure();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
    ro?.observe(stage);
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      s.wheel({ deltaX: e.deltaX, deltaY: e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY, ctrlKey: e.ctrlKey, metaKey: e.metaKey, shiftKey: e.shiftKey }, screenPt(e));
    };
    svg.addEventListener("wheel", wheel, { passive: false });
    onCleanup(() => {
      ro?.disconnect();
      svg.removeEventListener("wheel", wheel);
    });
  });

  // ---- pointer ----
  const onPointerDown = (e: PointerEvent) => {
    pointers.set(e.pointerId, screenPt(e));
    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      pinch = { dist: Math.hypot(a.x - b.x, a.y - b.y) };
      s.endMove(true);
      s.setMarquee(null);
      gesture = null;
      return;
    }
    svg.setPointerCapture(e.pointerId);
    stage.focus({ preventScroll: true });
    const sp = screenPt(e);
    if (e.button === 1 || (e.button === 0 && spaceDown())) {
      gesture = { kind: "pan", from: sp, view: s.view() };
      e.preventDefault();
      return;
    }
    if (e.button !== 0) return;
    const p = worldPt(e);
    const additive = e.shiftKey || e.ctrlKey || e.metaKey;
    const port = edit() ? s.hit.port(p, ["out"]) : null;
    if (port) {
      s.beginConnect(port.id, p);
      gesture = { kind: "connect" };
      return;
    }
    const id = s.hit.node(p);
    if (id) {
      s.setFocusId(id);
      els.get(id)?.focus({ preventScroll: true });
      if (additive) s.toggleNode(id);
      else if (!s.selNodes().has(id)) s.select([id]);
      gesture = { kind: "move", id, from: sp, started: false, clickSelect: !additive && s.selNodes().has(id) && s.selection().nodes.length > 1 };
      return;
    }
    const eid = s.hit.edge(p);
    if (eid) {
      s.select([], [eid]);
      s.setFocusId(null);
      return;
    }
    if (!additive) s.clearSelection();
    gesture = { kind: "marquee", a: p, additive };
    s.setMarquee({ x: p.x, y: p.y, w: 0, h: 0 });
  };

  const onPointerMove = (e: PointerEvent) => {
    if (pointers.has(e.pointerId)) pointers.set(e.pointerId, screenPt(e));
    if (pinch && pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      const d = Math.hypot(a.x - b.x, a.y - b.y);
      s.setView(zoomAt(s.view(), { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 }, d / pinch.dist));
      pinch = { dist: d };
      return;
    }
    if (!gesture) return;
    const sp = screenPt(e);
    const k = s.view().k;
    switch (gesture.kind) {
      case "pan":
        s.setView({ ...gesture.view, x: gesture.view.x + sp.x - gesture.from.x, y: gesture.view.y + sp.y - gesture.from.y });
        break;
      case "marquee": {
        const r = rectFrom(gesture.a, worldPt(e));
        s.setMarquee(r);
        break;
      }
      case "move": {
        const dx = sp.x - gesture.from.x;
        const dy = sp.y - gesture.from.y;
        if (!gesture.started) {
          if (Math.hypot(dx, dy) < 4 || !edit()) return;
          gesture.started = true;
          s.beginMove(s.selection().nodes.includes(gesture.id) ? s.selection().nodes : [gesture.id], gesture.id);
        }
        s.updateMove(dx / k, dy / k, s.snapOn() && !e.altKey);
        break;
      }
      case "connect":
        s.moveConnect(worldPt(e));
        break;
    }
  };

  const onPointerUp = (e: PointerEvent) => {
    pointers.delete(e.pointerId);
    if (pointers.size < 2) pinch = null;
    const g = gesture;
    gesture = null;
    if (!g) return;
    switch (g.kind) {
      case "marquee": {
        const r = s.marquee();
        s.setMarquee(null);
        if (r && (r.w > 3 || r.h > 3)) {
          const ids = s.hit.rect(r);
          batch(() => s.select(ids, [], g.additive));
        }
        break;
      }
      case "move":
        if (g.started) s.endMove();
        else if (g.clickSelect) s.select([g.id]);
        break;
      case "connect":
        s.endConnect(true);
        break;
    }
  };
  const onPointerCancel = (e: PointerEvent) => {
    pointers.delete(e.pointerId);
    if (gesture?.kind === "move") s.endMove(true);
    if (gesture?.kind === "connect") s.endConnect(false);
    s.setMarquee(null);
    gesture = null;
  };

  const onDblClick = (e: MouseEvent) => {
    const id = s.hit.node(worldPt(e));
    if (id) props.onInspect?.({ kind: "node", id });
    else if (!s.hit.edge(worldPt(e)) && !s.def().nodes.length) return;
  };

  // ---- drop from the palette ----
  const onDragOver = (e: DragEvent) => {
    if (!edit() || !e.dataTransfer?.types.includes(DRAG_TYPE)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    setDropHot(true);
  };
  const onDrop = (e: DragEvent) => {
    setDropHot(false);
    const kind = e.dataTransfer?.getData(DRAG_TYPE);
    if (!edit() || !kind) return;
    e.preventDefault();
    const p = worldPt(e);
    s.addNodeAt(kind as never, { x: snap(p.x - NODE_W / 2), y: snap(p.y - NODE_H / 2) });
  };

  // ---- keyboard ----
  const focusDom = () => {
    const id = s.focusId();
    if (id && stage.contains(document.activeElement)) els.get(id)?.focus({ preventScroll: true });
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const el = e.target as HTMLElement;
    if (el.closest("input, textarea, select, [contenteditable]")) return;
    if (e.key === " " && !e.repeat) {
      setSpaceDown(true);
      e.preventDefault();
      return;
    }
    if (e.key === "Escape" && gesture) {
      if (gesture.kind === "move") s.endMove(true);
      if (gesture.kind === "connect") s.endConnect(false);
      s.setMarquee(null);
      gesture = null;
      e.preventDefault();
      return;
    }
    // Arrow keys pan an empty canvas.
    if (!s.def().nodes.length && e.key.startsWith("Arrow")) {
      s.panKeys(e.key === "ArrowLeft" ? 60 : e.key === "ArrowRight" ? -60 : 0, e.key === "ArrowUp" ? 60 : e.key === "ArrowDown" ? -60 : 0);
      e.preventDefault();
      return;
    }
    if (s.handleKey(e)) {
      e.preventDefault();
      e.stopPropagation();
      queueMicrotask(focusDom);
    }
  };
  const onKeyUp = (e: KeyboardEvent) => e.key === " " && setSpaceDown(false);

  const clip = {
    copy: (e: ClipboardEvent) => {
      const text = s.copySelection();
      if (text) (e.clipboardData?.setData("text/plain", text), e.preventDefault());
    },
    cut: (e: ClipboardEvent) => {
      const text = s.cutSelection();
      if (text) (e.clipboardData?.setData("text/plain", text), e.preventDefault());
    },
    paste: (e: ClipboardEvent) => {
      if (s.paste(e.clipboardData?.getData("text/plain"))) e.preventDefault();
    },
  };

  // ---- derived drawing data ----
  const visible = createMemo(() => {
    const ids = s.order();
    if (ids.length <= CULL_FROM) return ids;
    const vis = inflate(visibleWorld(s.view(), s.size()), 300);
    const keep = new Set([...s.selection().nodes, ...(s.focusId() ? [s.focusId()!] : []), ...(s.drag()?.ids ?? [])]);
    const pos = s.basePos();
    return ids.filter((id) => keep.has(id) || (pos.get(id) && intersects({ ...pos.get(id)!, w: NODE_W, h: NODE_H }, vis)));
  });
  const visibleSet = createMemo(() => new Set(visible()));
  const edgeIds = createMemo(() => {
    const d = s.def();
    if (d.nodes.length <= CULL_FROM) return d.edges.map((e) => e.id);
    const vs = visibleSet();
    return d.edges.filter((e) => vs.has(e.from) || vs.has(e.to)).map((e) => e.id);
  });

  const bands = createMemo(() => {
    const pos = s.livePos();
    const out: { key: string; rect: Rect; label: string; stage: number; parallel: boolean }[] = [];
    for (const st of s.stages()) {
      const boxes = st.nodes.map((id) => pos.get(id)).filter((p): p is Pt => !!p).map((p) => ({ x: p.x, y: p.y, w: NODE_W, h: NODE_H }));
      const u = union(boxes);
      if (!u) continue;
      const parallel = st.nodes.length > 1;
      if (!parallel && !runMode()) continue;
      out.push({ key: String(st.index), stage: st.index, parallel, label: parallel ? t("loops.canvas.band.parallel") : t("loops.canvas.band.stage", { n: st.index + 1 }), rect: { x: u.x - 16, y: u.y - 34, w: u.w + 32, h: u.h + 50 } });
    }
    return out;
  });

  const connectPath = () => {
    const c = s.connecting();
    if (!c) return "";
    const a = s.posOf(c.from);
    if (!a) return "";
    const sx = a.x + NODE_W;
    const sy = a.y + NODE_H / 2;
    const dx = Math.max(40, Math.abs(c.to.x - sx) / 2);
    return `M${sx} ${sy}C${sx + dx} ${sy} ${c.to.x - dx} ${c.to.y} ${c.to.x} ${c.to.y}`;
  };

  const header = () => {
    const o = s.overlay();
    if (!o) return null;
    const pct = (used: number, max: number | null) => (max ? Math.min(100, (used / max) * 100) : 0);
    return {
      status: o.status.state,
      done: o.progress.done,
      total: o.progress.total,
      pct: o.progress.total ? (o.progress.done / o.progress.total) * 100 : 0,
      tokens: `${compactNumber(o.tokens.used)}${o.tokens.max ? ` / ${compactNumber(o.tokens.max)}` : ""}`,
      tokPct: pct(o.tokens.used, o.tokens.max),
      time: `${duration(o.elapsedMs.used)}${o.elapsedMs.max ? ` / ${duration(o.elapsedMs.max)}` : ""}`,
      timePct: pct(o.elapsedMs.used, o.elapsedMs.max),
    };
  };

  const ctx = (): InspectorContext => ({ store: s, selection: s.selection() });

  return (
    <div class={`lc ${props.class ?? ""}`} data-mode={runMode() ? "run" : edit() ? "edit" : "view"} data-lod={s.view().k < LOD_ZOOM ? "low" : "full"}>
      <Show when={!props.hidePalette && edit()}>
        <Palette store={s} templates={props.templates} onTemplate={props.onTemplate} />
      </Show>
      <div class="lc-main">
        <Show when={header()}>
          {(h) => (
            <div class="lc-run-head" data-state={h().status}>
              <strong>{t("loops.canvas.run.title")}</strong>
              <span class="lc-run-state">{t(`loops.canvas.run.status.${h().status}` as never)}</span>
              <span class="lc-meter" role="img" aria-label={t("loops.canvas.run.progress", { done: h().done, total: h().total })}>
                <i style={{ width: `${h().pct}%` }} />
                <b>{t("loops.canvas.run.progress", { done: h().done, total: h().total })}</b>
              </span>
              <span class="lc-meter" data-warn={h().tokPct > 85 ? "" : undefined}>
                <i style={{ width: `${h().tokPct}%` }} />
                <b>{t("loops.canvas.run.tokens", { used: h().tokens.split(" / ")[0], max: h().tokens.includes(" / ") ? ` / ${h().tokens.split(" / ")[1]}` : "" })}</b>
              </span>
              <span class="lc-meter" data-warn={h().timePct > 85 ? "" : undefined}>
                <i style={{ width: `${h().timePct}%` }} />
                <b>{t("loops.canvas.run.time", { used: h().time.split(" / ")[0], max: h().time.includes(" / ") ? ` / ${h().time.split(" / ")[1]}` : "" })}</b>
              </span>
            </div>
          )}
        </Show>
        <Toolbar store={s} minimap={showMini()} onMinimap={setShowMini} />
        <div
          ref={stage}
          class="lc-stage"
          classList={{ "is-pan": spaceDown(), "is-drop": dropHot() }}
          tabindex={-1}
          style={{ "background-size": `${20 * s.view().k}px ${20 * s.view().k}px`, "background-position": `${s.view().x}px ${s.view().y}px` }}
          onKeyDown={onKeyDown}
          onKeyUp={onKeyUp}
          onCopy={clip.copy}
          onCut={clip.cut}
          onPaste={clip.paste}
          onDragOver={onDragOver}
          onDragLeave={() => setDropHot(false)}
          onDrop={onDrop}
        >
          <svg
            ref={svg}
            class="lc-svg"
            role="group"
            aria-label={t("loops.canvas.a11y.canvas")}
            aria-describedby="lc-help lc-summary"
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={onPointerCancel}
            onDblClick={onDblClick}
          >
            <defs>
              <For each={["success", "failure", "always", "approved", "rejected", "return"] as const}>
                {(k) => (
                  <marker id={`lc-arrow-${k}`} class="lc-arrow" data-kind={k} viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto">
                    <path d="M0 0 L10 5 L0 10 z" />
                  </marker>
                )}
              </For>
            </defs>
            <g transform={`translate(${s.view().x} ${s.view().y}) scale(${s.view().k})`}>
              <g class="lc-bands" aria-hidden="true">
                <For each={bands()}>
                  {(b) => (
                    <g class="lc-band" data-parallel={b.parallel ? "" : undefined}>
                      <rect x={b.rect.x} y={b.rect.y} width={b.rect.w} height={b.rect.h} rx={12} />
                      <text x={b.rect.x + 12} y={b.rect.y + 18}>{b.label.toLocaleUpperCase()}</text>
                    </g>
                  )}
                </For>
              </g>
              <g class="lc-edges" aria-hidden="true">
                <For each={edgeIds()}>{(id) => <EdgeView id={id} store={s} />}</For>
                <Show when={s.connecting()}>
                  <path class="lc-ghost" d={connectPath()} data-ok={s.connecting()!.target ? "" : undefined} />
                </Show>
              </g>
              <g class="lc-nodes" role="listbox" aria-multiselectable="true" aria-label={t("loops.canvas.a11y.canvas")}>
                <For each={visible()}>{(id) => <NodeCard id={id} store={s} onElement={(i, el) => (el ? els.set(i, el) : els.delete(i))} />}</For>
              </g>
              <Show when={s.marquee()}>
                <rect class="lc-marquee" x={s.marquee()!.x} y={s.marquee()!.y} width={s.marquee()!.w} height={s.marquee()!.h} />
              </Show>
            </g>
          </svg>
          <Show when={!s.def().nodes.length}>
            <div class="lc-empty">
              <h3>{t("loops.canvas.empty.title")}</h3>
              <p>{t("loops.canvas.empty.body")}</p>
            </div>
          </Show>
          <Show when={showMini() && s.def().nodes.length}>
            <Minimap store={s} />
          </Show>
          <Show when={s.link()}>
            <div class="lc-linkbar" role="status">{s.message()}</div>
          </Show>
          <p id="lc-help" class="ui-sr-only">{t("loops.canvas.a11y.help")}</p>
          <p id="lc-summary" class="ui-sr-only">{s.summary()}</p>
          <LiveRegion message={s.message()} />
        </div>
      </div>
      <Show when={!props.hideInspector}>
        <Show when={props.inspector} fallback={<Inspector store={s} onOpenStepList={props.onOpenStepList} />}>
          {props.inspector!(ctx())}
        </Show>
      </Show>
    </div>
  );
}
