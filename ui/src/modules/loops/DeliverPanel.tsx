import { createEffect, createSignal, For, on, Show } from "solid-js";
import { t } from "../../i18n";
import { call } from "../../ipc/rpc";
import { getTabType, openTab } from "../../platform/tabs";
import { Button, Checkbox, Dialog, ExternalLink, GitBranch, Icon, Input, SendHorizontal, ShieldAlert, TriangleAlert } from "../../ui-kit";
import { inTauri } from "../l10n/api";
import { loopsApi } from "./api";
import { lastGate, nodeLabel } from "./logic";
import type { DeliverPlan, DeliveryResult, LoopsError, RunView } from "./types";

const STATUS_WORD = { A: "loops.deliver.added", M: "loops.deliver.changed", D: "loops.deliver.deleted" } as const;

/**
 * The Deliver panel. Deliver stays off until the last human gate was approved (the engine only offers the delivery after it, and this
 * button repeats the rule), and it opens ONE confirmation dialog that shows exactly what the click will do.
 */
export function DeliverPanel(props: { view: RunView; canDeliver: boolean; onDone: () => void }) {
  const [dialog, setDialog] = createSignal(false);
  const [plan, setPlan] = createSignal<DeliverPlan | undefined>(undefined);
  const [target, setTarget] = createSignal("");
  const [ack, setAck] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const req = () => props.view.state.pendingDeliver;
  const done = (): DeliveryResult | null => props.view.delivery;
  const gate = () => lastGate(props.view.def);
  const why = () => (!req() ? "" : props.canDeliver ? "" : t("loops.deliver.needGate", { gate: gate() ? nodeLabel(gate()!) : "" }));

  const fetchPlan = async (branch?: string) => {
    setError(undefined);
    setBusy(true);
    try {
      const p = await loopsApi().deliverPlan(props.view.state.runId, branch?.trim() || undefined);
      setPlan(p);
      setTarget(p.targetBranch);
      setAck(false);
    } catch (e) {
      setError(String((e as { message?: string }).message ?? e));
      setPlan(undefined);
    } finally {
      setBusy(false);
    }
  };
  const show = async () => {
    setDialog(true);
    await fetchPlan();
  };
  createEffect(on(dialog, (o) => !o && (setPlan(undefined), setError(undefined), setAck(false))));
  const go = async () => {
    const p = plan();
    if (!p) return;
    setBusy(true);
    setError(undefined);
    try {
      await loopsApi().deliver(props.view.state.runId, p.planHash, target() === p.sourceBranch ? undefined : target(), p.needsProtectedConfirm && ack() ? p.targetBranch : undefined);
      setDialog(false);
      props.onDone();
    } catch (e) {
      const err = e as LoopsError;
      setError(err.message ?? String(e));
      // the files changed since the dialog was drawn: show the new plan, a click is needed again
      if (err.code === "deliverPlanChanged") await fetchPlan(target() !== p.sourceBranch ? target() : undefined);
    } finally {
      setBusy(false);
    }
  };
  const openLink = (url: string) => (inTauri() ? void call("open_external", { url }) : window.open(url, "_blank", "noopener,noreferrer"));
  const prTab = () => getTabType("pr") !== undefined;

  return (
    <section class="loops-deliver" id="loops-deliver" aria-label={t("loops.deliver.title")} data-testid="loops-deliver" tabIndex={-1}>
      <h3 class="loops-h"><Icon icon={SendHorizontal} size={16} />{t("loops.deliver.title")}</h3>
      <Show when={done()}>
        {(d) => (
          <div class="loops-delivered" data-testid="loops-delivered">
            <p><strong>{t("loops.deliver.done", { branch: d().branch })}</strong> <code>{d().commit.slice(0, 12)}</code></p>
            <p class="loops-hint">{t("loops.deliver.doneHint")}</p>
            <div class="loops-row">
              <Show when={prTab()}><Button size="sm" variant="secondary" icon={GitBranch} onClick={() => void openTab({ type: "pr", id: "pr", title: t("loops.deliver.prTab") })}>{t("loops.deliver.openPr")}</Button></Show>
              <Show when={d().compareUrl}>{(u) => <Button size="sm" variant="ghost" icon={ExternalLink} onClick={() => openLink(u())}>{t("loops.deliver.compare")}</Button>}</Show>
            </div>
          </div>
        )}
      </Show>
      <Show when={!done() && req()} fallback={<Show when={!done()}><p class="loops-hint">{t("loops.deliver.notYet")}</p></Show>}>
        {(r) => (
          <>
            <p><strong>{r().title}</strong></p>
            <p class="loops-hint">{t("loops.deliver.from", { step: r().fromStep, v: r().version })}</p>
            <pre class="loops-pre ui-mono ui-selectable">{r().summary}</pre>
            <Show when={props.view.state.delivering !== null}>
              <p class="loops-error" role="alert" data-testid="loops-delivering">{t("loops.deliver.underway")}</p>
              <div class="loops-row">
                <Button size="sm" variant="secondary" onClick={() => void loopsApi().resolveDelivery(props.view.state.runId, "delivered", "by hand").then(props.onDone)}>{t("loops.deliver.didHappen")}</Button>
                <Button size="sm" variant="secondary" onClick={() => void loopsApi().resolveDelivery(props.view.state.runId, "notDelivered").then(props.onDone)}>{t("loops.deliver.didNot")}</Button>
                <Button size="sm" variant="ghost" onClick={() => void loopsApi().resolveDelivery(props.view.state.runId, "declined").then(props.onDone)}>{t("loops.deliver.decline")}</Button>
              </div>
            </Show>
            <div class="loops-row">
              <Button variant="primary" icon={SendHorizontal} disabled={!props.canDeliver} title={why() || undefined} aria-describedby={why() ? "loops-deliver-why" : undefined} onClick={() => void show()}>{t("loops.deliver.button")}</Button>
              <Show when={why()}><span class="loops-hint" id="loops-deliver-why">{why()}</span></Show>
            </div>
          </>
        )}
      </Show>

      <Dialog open={dialog()} onClose={() => setDialog(false)} size="lg" role="alertdialog" title={t("loops.confirm.title")} description={t("loops.confirm.desc")}
        footer={
          <>
            <Button variant="secondary" data-autofocus onClick={() => setDialog(false)}>{t("loops.cancel")}</Button>
            <Button variant="primary" loading={busy()} disabled={!plan() || (plan()!.needsProtectedConfirm && !ack()) || plan()!.files.length === 0} onClick={() => void go()}>{t("loops.confirm.go")}</Button>
          </>
        }>
        <Show when={plan()} fallback={<Show when={error()} fallback={<p class="loops-hint">{t("loops.confirm.loading")}</p>}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>}>
          {(p) => (
            <div class="loops-confirm" data-testid="loops-confirm">
              <dl class="loops-facts">
                <dt>{t("loops.confirm.message")}</dt><dd><pre class="loops-pre ui-mono ui-selectable" data-testid="loops-confirm-message">{p().message}</pre></dd>
                <dt>{t("loops.confirm.branch")}</dt>
                <dd>
                  <Input size="sm" class="loops-mono" aria-label={t("loops.confirm.branch")} value={target()} onInput={(e) => setTarget(e.currentTarget.value)} onChange={() => target() !== p().targetBranch && void fetchPlan(target())} />
                  <span class="loops-hint">{t("loops.confirm.branchHint", { source: p().sourceBranch })}</span>
                </dd>
                <dt>{t("loops.confirm.remote")}</dt><dd><code class="loops-mono" data-testid="loops-confirm-remote">{p().remote}: {p().remoteUrl}</code></dd>
                <dt>{t("loops.confirm.stat")}</dt><dd data-testid="loops-confirm-stat">{t("loops.confirm.statValue", { files: p().diffstat.files, plus: p().diffstat.insertions, minus: p().diffstat.deletions })}</dd>
              </dl>
              <h4 class="loops-h2">{t("loops.confirm.files")}</h4>
              <ul class="loops-files" role="list" data-testid="loops-confirm-files">
                <For each={p().files}>{(f) => <li><span class="loops-filestatus" data-status={f.status}>{t(STATUS_WORD[f.status])}</span> <code class="loops-mono">{f.path}</code></li>}</For>
              </ul>
              <Show when={p().files.length === 0}><p class="loops-error" role="alert">{t("loops.confirm.noFiles")}</p></Show>
              <Show when={p().blocked.length}>
                <p class="loops-note" role="note"><Icon icon={TriangleAlert} size={14} /> {t("loops.confirm.blocked", { files: p().blocked.join(", ") })}</p>
              </Show>
              <p class="loops-note" role="note">{t("loops.confirm.noForce")}</p>
              <Show when={p().needsProtectedConfirm}>
                <div class="loops-protected" role="group" data-testid="loops-protected">
                  <Icon icon={ShieldAlert} size={16} />
                  <Checkbox checked={ack()} onChange={setAck} label={t("loops.confirm.protected", { branch: p().targetBranch })} />
                </div>
              </Show>
              <Show when={error()}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>
            </div>
          )}
        </Show>
      </Dialog>
    </section>
  );
}
