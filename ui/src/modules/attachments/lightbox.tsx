// Image viewer: one global instance (mounted as an overlay); the composer chips and the transcript open it, with one picture or
// with several to page through (the pictures of a group of tool calls).
import { createMemo, createResource, createSignal, onCleanup, onMount, Show } from "solid-js";
import { ChevronLeft, ChevronRight, IconButton, Spinner, X } from "../../ui-kit";
import { t } from "../../i18n";

export interface LightboxImage {
  /** The picture, when it is at hand; else `load` fetches it once it is shown (undefined = it is gone). */
  src?: string;
  load?: () => Promise<string | undefined>;
  name: string;
  detail?: string;
}

const [gallery, setGallery] = createSignal<{ images: readonly LightboxImage[]; index: number } | null>(null);
export const lightboxImage = (): LightboxImage | null => {
  const g = gallery();
  return g ? (g.images[g.index] ?? null) : null;
};
export const openLightbox = (img: LightboxImage): void => openGallery([img], 0);
export const openGallery = (images: readonly LightboxImage[], index: number): void => void setGallery(images.length ? { images, index: Math.min(Math.max(index, 0), images.length - 1) } : null);
export const closeLightbox = (): void => void setGallery(null);
/** Pages by one; it stops at both ends. */
const page = (by: number): void => void setGallery((g) => (g && g.images[g.index + by] ? { ...g, index: g.index + by } : g));

export default function Lightbox() {
  const onKey = (e: KeyboardEvent) => {
    if (!gallery()) return;
    if (e.key === "Escape") closeLightbox();
    else if (e.key === "ArrowLeft") page(-1);
    else if (e.key === "ArrowRight") page(1);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  onMount(() => window.addEventListener("keydown", onKey, true));
  onCleanup(() => window.removeEventListener("keydown", onKey, true));
  const image = createMemo(lightboxImage);
  const [src] = createResource(
    () => image() ?? undefined,
    async (img) => ({ url: img.src ?? (await img.load?.()) }),
  );
  const many = () => (gallery()?.images.length ?? 0) > 1;
  const at = () => gallery()?.index ?? 0;
  return (
    <Show when={image()}>
      {(img) => (
        <div class="att-lightbox" role="dialog" aria-modal="true" aria-label={t("attach.previewOf", { name: img().name })} data-testid="att-lightbox" onClick={closeLightbox}>
          <div class="att-lightbox__bar" onClick={(e) => e.stopPropagation()}>
            <span class="att-lightbox__name ui-truncate">{img().name}</span>
            <Show when={img().detail}>
              <span class="att-lightbox__detail">{img().detail}</span>
            </Show>
            <Show when={many()}>
              <IconButton icon={ChevronLeft} label={t("attach.previous")} shortcut={["←"]} disabled={at() === 0} onClick={() => page(-1)} />
              <span class="att-lightbox__count ui-tnum" aria-live="polite">
                {at() + 1}/{gallery()?.images.length}
              </span>
              <IconButton icon={ChevronRight} label={t("attach.next")} shortcut={["→"]} disabled={at() === (gallery()?.images.length ?? 1) - 1} onClick={() => page(1)} />
            </Show>
            <IconButton icon={X} label={t("attach.closePreview")} shortcut={["Esc"]} onClick={closeLightbox} autofocus />
          </div>
          <Show when={!src.loading} fallback={<Spinner size={20} />}>
            <Show when={src()?.url} fallback={<span class="att-lightbox__gone">{t("chat.pictures.gone", { name: img().name })}</span>}>
              {(url) => <img class="att-lightbox__img" src={url()} alt={img().name} onClick={(e) => e.stopPropagation()} />}
            </Show>
          </Show>
        </div>
      )}
    </Show>
  );
}
