import { Show, type JSX } from "solid-js";
import { t } from "../../../i18n";
import { Columns3, Hash, IconButton, Copy, Maximize2, Plug, RotateCcw, RotateCw, Trash2, Undo2, ZoomIn, ZoomOut, LayoutGrid } from "../../../ui-kit";
import type { CanvasStore } from "./store";

export function Toolbar(props: { store: CanvasStore; minimap: boolean; onMinimap: (v: boolean) => void }): JSX.Element {
  const s = props.store;
  const edit = () => !s.readOnly();
  const hasSel = () => s.selection().nodes.length + s.selection().edges.length > 0;
  return (
    <div class="lc-toolbar" role="toolbar" aria-label={t("loops.canvas.a11y.canvas")}>
      <Show when={edit()}>
        <div class="lc-tool-group">
          <IconButton icon={Undo2} size="sm" label={t("loops.canvas.tool.undo")} tooltip={s.undoLabel() ? t("loops.canvas.tool.undoNamed", { label: s.undoLabel()! }) : undefined} shortcut={["⌘", "Z"]} disabled={!s.canUndo()} onClick={() => s.undo()} />
          <IconButton icon={RotateCw} size="sm" label={t("loops.canvas.tool.redo")} tooltip={s.redoLabel() ? t("loops.canvas.tool.redoNamed", { label: s.redoLabel()! }) : undefined} shortcut={["⌘", "⇧", "Z"]} disabled={!s.canRedo()} onClick={() => s.redo()} />
        </div>
        <div class="lc-tool-group">
          <IconButton icon={Plug} size="sm" label={t("loops.canvas.tool.link")} shortcut={["L"]} pressed={!!s.link()} onClick={() => (s.link() ? s.setLink(null) : s.startLinkMode())} />
          <IconButton icon={Copy} size="sm" label={t("loops.canvas.tool.duplicate")} shortcut={["⌘", "D"]} disabled={!s.selection().nodes.length} onClick={() => s.duplicateSelection()} />
          <IconButton icon={Trash2} size="sm" label={t("loops.canvas.tool.delete")} shortcut={["Del"]} disabled={!hasSel()} onClick={() => s.deleteSelection()} />
        </div>
        <div class="lc-tool-group">
          <IconButton icon={Columns3} size="sm" label={t("loops.canvas.tool.arrange")} onClick={() => s.relayout(true)} />
          <IconButton icon={RotateCcw} size="sm" label={t("loops.canvas.tool.reset")} onClick={() => s.relayout(false)} />
          <IconButton icon={Hash} size="sm" label={t("loops.canvas.tool.snap")} pressed={s.snapOn()} onClick={() => s.setSnapOn(!s.snapOn())} />
        </div>
      </Show>
      <div class="lc-tool-group">
        <IconButton icon={ZoomOut} size="sm" label={t("loops.canvas.tool.zoomOut")} shortcut={["-"]} onClick={() => s.zoomCentered(1 / 1.2)} />
        <button type="button" class="lc-zoom" aria-label={t("loops.canvas.tool.zoom100")} onClick={() => s.resetZoom()}>
          {Math.round(s.view().k * 100)}%
        </button>
        <IconButton icon={ZoomIn} size="sm" label={t("loops.canvas.tool.zoomIn")} shortcut={["+"]} onClick={() => s.zoomCentered(1.2)} />
        <IconButton icon={Maximize2} size="sm" label={t("loops.canvas.tool.fit")} shortcut={["F"]} onClick={() => s.fitAll()} />
        <IconButton icon={LayoutGrid} size="sm" label={t("loops.canvas.tool.minimap")} pressed={props.minimap} onClick={() => props.onMinimap(!props.minimap)} />
      </div>
    </div>
  );
}
