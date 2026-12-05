import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { Button, Icon, SquareTerminal } from "../../ui-kit";
import { focusRequest, guardKeys, keyClickTooSoon } from "../../components/chat/Cards";
import "../../components/chat/chat.css";
import { ScriptFacts } from "./ScriptFacts";
import type { ScriptItem } from "./types";

/** `--perm-max`: the card is never taller than the visible area it sits in, so its title and its buttons are always on screen. */
const MARGIN = 16;

/**
 * "Run this script?" in `ask` mode, by the 1.15 card rules (the same as the human gate's card, which reuses `components/chat/Cards.tsx`):
 * - it never takes the focus from a person who is typing (`focusRequest`);
 * - it is at most as tall as the visible area (`--perm-max`), the middle scrolls, the title and the buttons stay in view;
 * - Enter and Space within 600 ms of the card taking the focus are swallowed, and keys typed within 1.5 s go back to the composer;
 * - the FIRST button is Deny (it changes nothing: the step fails and the run moves on as for any failed step) and it is the one that
 *   gets the focus; Run is the filled button and never takes the focus.
 * The answer is bound to the exact hash shown on the card: if the request changes, it is a new question with a new hash.
 */
export function ScriptCard(props: { item: ScriptItem; title: string; onAnswer: (allow: boolean) => Promise<void> | void }) {
  let card: HTMLElement | undefined;
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const keys = guardKeys(() => card);
  const answer = async (allow: boolean) => {
    if (busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      await props.onAnswer(allow);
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
    queueMicrotask(() => focusRequest(props.item.hash, el));
  });
  return (
    <section class="perm loops-gate loops-scriptcard" data-class="exec" data-testid="loops-script-card" id={`loops-script-${props.item.hash}`} ref={(el) => (card = el)} role="group" aria-label={t("loops.script.aria", { step: props.item.nodeId })} tabIndex={-1} onKeyDown={(e) => keys.down(e)} onKeyUp={(e) => keys.up(e)}>
      <div class="perm__top">
        <div class="loops-gate__head"><Icon icon={SquareTerminal} size={20} /><strong>{t("loops.script.title", { title: props.title })}</strong></div>
        <p class="perm__note">{t("loops.script.note")}</p>
      </div>
      <div class="perm__body">
        <ScriptFacts argv={props.item.argv} stdin={props.item.stdin} env={props.item.env.map(([name, value]) => ({ name, value }))} mode={props.item.mode} writes={props.item.writes} timeoutSecs={props.item.timeoutSecs} />
        <p class="loops-hint">{t("loops.script.attempt", { n: props.item.attempt })}</p>
        <p class="loops-hint">{t("loops.script.hash")} <code class="loops-mono ui-selectable" data-testid="loops-script-hash">{props.item.hash}</code></p>
      </div>
      <div class="perm__foot">
        <div class="perm__actions">
          <Button size="xl" variant="secondary" class="perm__deny" data-primary="" disabled={busy()} title={t("loops.script.denyTip")} onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || void answer(false)}>{t("loops.script.deny")}</Button>
          <Button size="xl" variant="primary" disabled={busy()} title={t("loops.script.runTip")} onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || void answer(true)}>{t("loops.script.run")}</Button>
        </div>
        <Show when={error()}>{(e) => <p class="perm__error" role="alert">{e()}</p>}</Show>
      </div>
    </section>
  );
}
