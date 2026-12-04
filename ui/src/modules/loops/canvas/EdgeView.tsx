// One connection: the visible path, a wide invisible path for the pointer, a label for every kind but plain success and a
// badge when validation flagged it. Return edges are dashed with their attempt count and what they carry back.
import { Show, createMemo, type JSX } from "solid-js";
import { t, type MessageKey } from "../../../i18n";
import { worst } from "./issues";
import type { CanvasStore } from "./store";

const CHAR = 5.8;

export function EdgeView(props: { id: string; store: CanvasStore }): JSX.Element {
  const s = props.store;
  const edge = () => s.index().edges.get(props.id);
  const geom = createMemo(() => s.geomOf(props.id));
  const selected = () => s.selEdges().has(props.id);
  const sev = () => worst(s.issues().byEdge.get(props.id));
  const run = () => s.overlay()?.edges.get(props.id);
  const label = createMemo(() => {
    const e = edge();
    if (!e) return "";
    const r = run();
    if (e.kind === "return") {
      if (r) return t("loops.canvas.edge.returned", { taken: r.taken, max: r.max });
      const from = s.index().nodes.get(e.from);
      return t("loops.canvas.edge.returnLabel", { max: e.maxAttempts ?? "?", what: t(from?.spec.type === "humanGate" ? "loops.canvas.edge.whatNote" : "loops.canvas.edge.whatOutput") });
    }
    return e.kind === "success" ? "" : t(`loops.canvas.edge.${e.kind}` as MessageKey);
  });
  const state = () => {
    const r = run();
    if (!r) return undefined;
    const e = edge();
    return e?.kind === "return" ? (r.taken > 0 ? "arrived" : "idle") : r.state;
  };
  const w = () => label().length * CHAR + 16;

  return (
    <Show when={edge() && geom()}>
      <g class="lc-edge" data-kind={edge()!.kind} data-state={state()} data-sev={sev() ?? undefined} classList={{ "is-selected": selected() }} data-id={props.id}>
        <path class="lc-edge-hit" d={geom()!.d} />
        <path class="lc-edge-line" d={geom()!.d} marker-end={`url(#lc-arrow-${edge()!.kind})`} />
        <Show when={label()}>
          <g class="lc-edge-label" transform={`translate(${geom()!.label.x} ${geom()!.label.y})`}>
            <rect x={-w() / 2} y={-9} width={w()} height={18} rx={9} />
            <text y={3.6} text-anchor="middle">{label()}</text>
          </g>
        </Show>
        <Show when={sev()}>
          <g class="lc-badge lc-edge-badge" data-sev={sev()!} transform={`translate(${geom()!.label.x + (label() ? w() / 2 + 4 : 4)} ${geom()!.label.y - 7})`} role="img" aria-label={t(sev() === "error" ? "loops.canvas.badge.error" : "loops.canvas.badge.warning")}>
            <circle cx={7} cy={7} r={7} />
            <text x={7} y={10.5}>!</text>
          </g>
        </Show>
      </g>
    </Show>
  );
}
