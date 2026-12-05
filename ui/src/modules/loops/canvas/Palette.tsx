// The step palette: drag a kind onto the canvas or press Enter/click to add it at the middle of the view.
import { For, Show, type JSX } from "solid-js";
import { t, type MessageKey } from "../../../i18n";
import { LIMITS } from "./ops";
import { NODE_KINDS, type NodeKind } from "./model";
import type { CanvasStore } from "./store";

export const DRAG_TYPE = "application/x-intely-loop-step";

export interface TemplateItem {
  id: string;
  name: string;
  description: string;
  nodes: number;
}

export function Palette(props: { store: CanvasStore; templates?: TemplateItem[]; onTemplate?: (id: string) => void }): JSX.Element {
  const s = props.store;
  const full = () => s.def().nodes.length >= LIMITS.nodes;
  return (
    <aside class="lc-palette" aria-label={t("loops.canvas.palette.title")}>
      <h3 class="lc-h">{t("loops.canvas.palette.title")}</h3>
      <p class="lc-hint">{full() ? t("loops.canvas.palette.limit") : t("loops.canvas.palette.hint")}</p>
      <ul class="lc-palette-list">
        <For each={NODE_KINDS as readonly NodeKind[]}>
          {(k) => (
            <li>
              <button
                type="button"
                class="lc-palette-item"
                data-kind={k}
                draggable={!full()}
                disabled={full()}
                onClick={() => s.addNodeCentered(k)}
                onDragStart={(e) => {
                  e.dataTransfer?.setData(DRAG_TYPE, k);
                  e.dataTransfer?.setData("text/plain", k);
                  if (e.dataTransfer) e.dataTransfer.effectAllowed = "copy";
                }}
              >
                <span class="lc-palette-name">{t(`loops.canvas.kind.${k}` as MessageKey)}</span>
                <span class="lc-palette-desc">{t(`loops.canvas.kindDesc.${k}` as MessageKey)}</span>
              </button>
            </li>
          )}
        </For>
      </ul>
      <Show when={props.templates?.length}>
        <h3 class="lc-h">{t("loops.canvas.templates.title")}</h3>
        <ul class="lc-palette-list">
          <For each={props.templates}>
            {(tpl) => (
              <li>
                <button type="button" class="lc-palette-item lc-template" onClick={() => props.onTemplate?.(tpl.id)}>
                  <span class="lc-palette-name">{tpl.name}</span>
                  <span class="lc-palette-desc">{tpl.description}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </aside>
  );
}
