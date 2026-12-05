// The minimap: one rectangle per occupied cell (see minimap.ts), the visible area as a frame, click and drag to move there.
import { For, createMemo, type JSX } from "solid-js";
import { t } from "../../../i18n";
import { miniToWorld } from "./minimapModel";
import type { CanvasStore } from "./store";
import { centerOn } from "./viewport";

export const MINI_W = 188;
export const MINI_H = 120;

export function Minimap(props: { store: CanvasStore }): JSX.Element {
  const s = props.store;
  const model = createMemo(() => s.mini({ w: MINI_W, h: MINI_H }));
  const go = (e: PointerEvent) => {
    const r = (e.currentTarget as Element).getBoundingClientRect();
    const w = miniToWorld(model(), { x: e.clientX - r.left, y: e.clientY - r.top });
    s.setView(centerOn(s.view(), w, s.size()));
  };
  return (
    <div class="lc-mini" role="img" aria-label={t("loops.canvas.tool.minimap")}>
      <svg
        width={MINI_W}
        height={MINI_H}
        viewBox={`0 0 ${MINI_W} ${MINI_H}`}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          go(e);
        }}
        onPointerMove={(e) => e.buttons === 1 && go(e)}
      >
        <For each={model().rects}>{(r) => <rect class="lc-mini-node" data-tone={r.tone} x={r.x} y={r.y} width={r.w} height={r.h} rx={1.5} />}</For>
        <rect class="lc-mini-view" x={model().viewport.x} y={model().viewport.y} width={model().viewport.w} height={model().viewport.h} />
      </svg>
    </div>
  );
}
