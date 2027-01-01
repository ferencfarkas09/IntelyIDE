import type { AttachmentRef } from "@intely/protocol";
import { createMemo, createResource, For, Show } from "solid-js";
import { thumbUrl } from "../../modules/attachments/Chips";
import { openGallery } from "../../modules/attachments/lightbox";
import { formatBytes } from "../../modules/attachments/types";
import "../../modules/attachments/attachments.css";
import { Icon, ImageIcon } from "../../ui-kit";
import { t } from "../../i18n";

/** One picture a tool returned. The store drops pictures after a week: what is gone keeps its place and says so. */
function Picture(props: { item: AttachmentRef; onOpen: () => void }) {
  const [src] = createResource(() => props.item.id, thumbUrl);
  return (
    <Show
      when={src()}
      fallback={
        <span class="pic pic--none" title={src.loading ? props.item.name : t("chat.pictures.gone", { name: props.item.name })} data-loading={src.loading ? "" : undefined}>
          <Icon icon={ImageIcon} size={14} />
          <Show when={!src.loading}>
            <span class="ui-sr-only">{t("chat.pictures.gone", { name: props.item.name })}</span>
          </Show>
        </span>
      }
    >
      {(url) => (
        <button type="button" class="pic" aria-label={t("attach.preview", { name: props.item.name })} title={props.item.name} data-testid="tool-picture" onClick={props.onOpen}>
          <img src={url()} alt={props.item.name} />
        </button>
      )}
    </Show>
  );
}

/**
 * The pictures of one or more tool calls, in order. `max`: only the newest ones are drawn, with "+N" for the rest in front of them
 * (the one line of a folded group). Any of them opens the viewer, which pages through all of them.
 */
export function Pictures(props: { items: readonly AttachmentRef[]; max?: number; size?: "line" | "card" }) {
  const hidden = () => (props.max !== undefined ? Math.max(0, props.items.length - props.max) : 0);
  const shown = createMemo(() => props.items.slice(hidden()));
  const open = (index: number) =>
    openGallery(
      props.items.map((i) => ({ name: i.name, detail: formatBytes(i.size), load: () => thumbUrl(i.id) })),
      index,
    );
  return (
    <Show when={props.items.length > 0}>
      <div class="pics" data-size={props.size ?? "card"} role="group" aria-label={t("chat.pictures", { n: props.items.length })} data-testid="tool-pictures">
        <Show when={hidden() > 0}>
          <button type="button" class="pics__more ui-tnum" aria-label={t("chat.pictures.all", { n: props.items.length })} onClick={() => open(0)}>
            +{hidden()}
          </button>
        </Show>
        <For each={shown()}>{(item, i) => <Picture item={item} onOpen={() => open(hidden() + i())} />}</For>
      </div>
    </Show>
  );
}
