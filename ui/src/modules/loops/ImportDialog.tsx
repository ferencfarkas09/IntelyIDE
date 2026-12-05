import { createEffect, createSignal, For, on, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { Badge, Button, Dialog, FileJson, Icon, TextArea, TriangleAlert, Upload } from "../../ui-kit";
import { loopsApi } from "./api";
import { ValidationPanel } from "./ValidationPanel";
import type { ReviewView, ReviewFlag } from "./types";

const FLAG_KEY: Record<ReviewFlag["flag"], MessageKey> = {
  runsScripts: "loops.review.flag.runsScripts",
  usesServer: "loops.review.flag.usesServer",
  automaticApproval: "loops.review.flag.automaticApproval",
  shellInline: "loops.review.flag.shellInline",
};

/** The review of a loop file: what it will do, and what to look at before it is saved. Nothing is saved from here but by the button. */
export function ReviewScreen(props: { review: ReviewView }) {
  const s = () => props.review.summary;
  return (
    <div class="loops-review" data-testid="loops-review">
      <Show when={props.review.parseError}>{(e) => <p class="loops-error" role="alert">{t("loops.review.parseError", { error: e() })}</p>}</Show>
      <Show when={s()}>
        {(sum) => (
          <>
            <h3 class="loops-h">{sum().name || sum().id}<Badge tone="neutral">{sum().id}</Badge></h3>
            <Show when={sum().description}><p class="loops-hint">{sum().description}</p></Show>
            <Show when={sum().flags.length}>
              <ul class="loops-flags" role="list" aria-label={t("loops.review.flags")}>
                <For each={sum().flags}>
                  {(f) => (
                    <li class="loops-flag"><Icon icon={TriangleAlert} size={14} /> {t(FLAG_KEY[f.flag], { nodes: f.nodes.join(", "), id: "id" in f ? f.id : "" })}</li>
                  )}
                </For>
              </ul>
            </Show>
            <dl class="loops-facts">
              <dt>{t("loops.review.steps")}</dt><dd>{t("loops.review.stepsValue", { agents: sum().agents.length, scripts: sum().scripts.length, gates: sum().gates, delivers: sum().delivers })}</dd>
              <dt>{t("loops.review.stages")}</dt><dd>{sum().stages.map((x) => `${x.index + 1}: ${x.nodes.join(" + ")}`).join("  ·  ") || "-"}</dd>
              <dt>{t("loops.review.rounds")}</dt><dd>{t("loops.review.roundsValue", { n: sum().maxReturns })}</dd>
              <dt>{t("loops.review.budget")}</dt><dd>{t("loops.review.budgetValue", { tokens: (sum().budget.maxTokens ?? 0).toLocaleString(), minutes: Math.round((sum().budget.maxSeconds ?? 0) / 60) })}</dd>
              <dt>{t("loops.review.approval")}</dt><dd>{t(`loops.mode.${sum().approval}` as MessageKey)}</dd>
            </dl>
            <Show when={sum().agents.length}>
              <h4 class="loops-h2">{t("loops.review.agents")}</h4>
              <ul class="loops-plain" role="list">
                <For each={sum().agents}>{(a) => <li><code>{a.node}</code> · {a.role} · {a.provider} {a.model} · {t(`loops.place.${a.place.kind}` as MessageKey)} · {t(`loops.mode.${a.approval}` as MessageKey)}</li>}</For>
              </ul>
            </Show>
            <Show when={sum().scripts.length}>
              <h4 class="loops-h2">{t("loops.review.scripts")}</h4>
              <ul class="loops-plain" role="list">
                <For each={sum().scripts}>{(x) => <li><code>{x.node}</code> · <code class="loops-mono">{x.argv.join(" ")}</code></li>}</For>
              </ul>
              <p class="loops-note" role="note">{t("loops.review.scriptsNote")}</p>
            </Show>
          </>
        )}
      </Show>
      <ValidationPanel report={props.review.report} />
    </div>
  );
}

/** Import: paste a loop file (or choose one), see the review, save only a valid one. */
export function ImportDialog(props: { open: boolean; onClose: () => void; onImported: (def: ReviewView["def"] & object, saved: boolean) => void }) {
  const [text, setText] = createSignal("");
  const [review, setReview] = createSignal<ReviewView | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  let token = 0;
  createEffect(on(() => props.open, (o) => o && (setText(""), setReview(undefined), setError(undefined))));
  const run = async () => {
    const mine = ++token;
    setBusy(true);
    try {
      const r = await loopsApi().importReview(text());
      if (mine === token) setReview(r);
    } catch (e) {
      if (mine === token) setError(String((e as { message?: string }).message ?? e));
    } finally {
      if (mine === token) setBusy(false);
    }
  };
  const pick = (f: File | undefined) => f && f.size <= 512 * 1024 && void f.text().then((x) => (setText(x), void run()));
  const open = () => review()?.def;
  return (
    <Dialog open={props.open} onClose={props.onClose} size="lg" title={t("loops.import.title")} description={t("loops.import.desc")}
      footer={
        <>
          <Button variant="secondary" onClick={props.onClose}>{t("loops.cancel")}</Button>
          <Button variant="secondary" disabled={!open()} onClick={() => open() && props.onImported(open()!, false)}>{t("loops.import.edit")}</Button>
          <Button variant="primary" disabled={!review()?.canSave} onClick={() => open() && props.onImported(open()!, true)}>{t("loops.import.save")}</Button>
        </>
      }>
      <div class="loops-import">
        <TextArea aria-label={t("loops.import.text")} class="loops-mono" rows={8} placeholder={'{ "schema": 1, "id": "...", "nodes": [...] }'} value={text()} onInput={(e) => setText(e.currentTarget.value)} data-autofocus />
        <div class="loops-import__bar">
          <label class="ui-btn loops-file" data-variant="secondary"><Icon icon={Upload} size={14} /> {t("loops.import.file")}<input type="file" accept=".json,application/json" class="loops-visually-hidden" onChange={(e) => pick(e.currentTarget.files?.[0])} /></label>
          <Button variant="primary" icon={FileJson} loading={busy()} disabled={!text().trim()} onClick={() => void run()}>{t("loops.import.review")}</Button>
        </div>
        <Show when={error()}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>
        <Show when={review()}>{(r) => <ReviewScreen review={r()} />}</Show>
      </div>
    </Dialog>
  );
}
