import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { Button, Input, ShieldCheck, Icon } from "../../ui-kit";
import { focusRequest, guardKeys, keyClickTooSoon } from "../../components/chat/Cards";
import "../../components/chat/chat.css";
import type { GateItem } from "./types";

/** `--perm-max`: the card is never taller than the visible area it sits in, so its title and its buttons are always on screen. */
const MARGIN = 16;

/**
 * A human gate as a card, by the 1.15 card rules (components/chat/Cards.tsx, which this reuses):
 * - it never takes the focus from a person who is typing (`focusRequest` checks the composer and any field with text);
 * - it is at most as tall as the visible area (`--perm-max`), the middle scrolls, the title and the buttons stay in view;
 * - Enter and Space within 600 ms of the card taking the focus are swallowed, and keys typed within 1.5 s go back to the composer;
 * - the first button is the one that changes nothing for the loop's progress (Reject, which sends the work back), and it is the one
 *   that gets the focus; Approve is the filled button and never takes the focus.
 */
export function GateCard(props: { item: GateItem; title: string; onAnswer: (approve: boolean, note: string) => Promise<void> | void; onOpen: (step: string, version: number) => void }) {
  let card: HTMLElement | undefined;
  const [note, setNote] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const keys = guardKeys(() => card);
  const answer = async (approve: boolean) => {
    if (busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      await props.onAnswer(approve, note().trim());
    } catch (e) {
      setError(String((e as { message?: string }).message ?? e));
    } finally {
      setBusy(false);
    }
  };
  onMount(() => {
    const el = card!;
    const area = el.closest<HTMLElement>(".ui-scroll__viewport");
    const fit = () => area && area.clientHeight > 0 && el.style.setProperty("--perm-max", `${Math.max(area.clientHeight - MARGIN, 160)}px`);
    fit();
    const ro = typeof ResizeObserver === "undefined" || !area ? undefined : new ResizeObserver(fit);
    if (area) ro?.observe(area);
    onCleanup(() => ro?.disconnect());
    queueMicrotask(() => focusRequest(props.item.requestId, el));
  });
  return (
    <section class="perm loops-gate" data-class="read" data-testid="loops-gate" id={`loops-gate-${props.item.requestId}`} ref={(el) => (card = el)} role="group" aria-label={t("loops.gate.aria", { step: props.item.nodeId })} tabIndex={-1} onKeyDown={(e) => keys.down(e)} onKeyUp={(e) => keys.up(e)}>
      <div class="perm__top">
        <div class="loops-gate__head"><Icon icon={ShieldCheck} size={20} /><strong>{t("loops.gate.title", { title: props.title })}</strong></div>
        <p class="perm__note">{props.item.message || t("loops.gate.defaultMessage")}</p>
      </div>
      <div class="perm__body">
        <Show when={props.item.steps.length} fallback={<p class="perm__note">{t("loops.gate.noResults")}</p>}>
          <ul class="loops-gate__steps" role="list">
            <For each={props.item.steps}>
              {(s) => (
                <li>
                  <div class="loops-gate__stephead"><code>{s.nodeId}</code> <span class="loops-hint">v{s.version}</span>
                    <Button size="sm" variant="ghost" onClick={() => props.onOpen(s.nodeId, s.version)}>{t("loops.versions.open")}</Button></div>
                  <pre class="perm__code ui-mono ui-selectable">{s.summary}</pre>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Input size="sm" aria-label={t("loops.gate.note")} placeholder={t("loops.gate.note")} value={note()} maxLength={4000} onInput={(e) => setNote(e.currentTarget.value)} />
      </div>
      <div class="perm__foot">
        <div class="perm__actions">
          <Button size="xl" variant="secondary" class="perm__deny" data-primary="" disabled={busy()} title={t("loops.gate.rejectTip")} onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || void answer(false)}>{t("loops.gate.reject")}</Button>
          <Button size="xl" variant="primary" disabled={busy()} title={t("loops.gate.approveTip")} onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || void answer(true)}>{t("loops.gate.approve")}</Button>
        </div>
        <Show when={error()}>{(e) => <p class="perm__error" role="alert">{e()}</p>}</Show>
      </div>
    </section>
  );
}
