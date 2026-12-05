import { createEffect, createSignal, For, on, Show } from "solid-js";
import { t } from "../../i18n";
import { call } from "../../ipc/rpc";
import { getTabType, openTab } from "../../platform/tabs";
import { Button, Checkbox, Dialog, ExternalLink, GitBranch, Icon, Input, Search, SendHorizontal, ShieldAlert, TriangleAlert } from "../../ui-kit";
import { inTauri } from "../l10n/api";
import { loopsApi } from "./api";
import { lastGate, nodeLabel } from "./logic";
import type { DeliverPlan, DeliveryResult, LoopsError, RemoteCheck, RunView } from "./types";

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
  /** Tracked secret-named files the person ticked (left out otherwise). */
  const [sens, setSens] = createSignal<string[]>([]);
  /** What the last push said, kept for the "did it happen?" question. */
  const [pushError, setPushError] = createSignal<string | undefined>(undefined);
  const [check, setCheck] = createSignal<RemoteCheck | undefined>(undefined);
  const [checkError, setCheckError] = createSignal<string | undefined>(undefined);
  const [resolveError, setResolveError] = createSignal<string | undefined>(undefined);
  const req = () => props.view.state.pendingDeliver;
  const done = (): DeliveryResult | null => props.view.delivery;
  const gate = () => lastGate(props.view.def);
  const why = () => (!req() || props.view.state.delivering !== null ? "" : props.canDeliver ? "" : t("loops.deliver.needGate", { gate: gate() ? nodeLabel(gate()!) : "" }));

  const fetchPlan = async (branch?: string, confirmSensitive: string[] = sens()) => {
    setError(undefined);
    setBusy(true);
    try {
      const p = await loopsApi().deliverPlan(props.view.state.runId, branch?.trim() || undefined, confirmSensitive);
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
    setSens([]);
    setPushError(undefined);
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
      await loopsApi().deliver(props.view.state.runId, p.planHash, target() === p.sourceBranch ? undefined : target(), p.needsProtectedConfirm && ack() ? p.targetBranch : undefined, sens());
      setDialog(false);
      props.onDone();
    } catch (e) {
      const err = e as LoopsError;
      // The push failed or timed out: the remote may hold the commit. The run stays in `delivering` and the person decides.
      if (err.code === "deliverInterrupted") {
        setPushError(err.message ?? String(e));
        setCheck(undefined);
        setDialog(false);
        props.onDone();
        return;
      }
      setError(err.message ?? String(e));
      // the files changed since the dialog was drawn: show the new plan, a click is needed again
      if (err.code === "deliverPlanChanged") await fetchPlan(target() !== p.sourceBranch ? target() : undefined);
    } finally {
      setBusy(false);
    }
  };
  const toggleSensitive = async (path: string, on: boolean) => {
    const next = on ? [...sens(), path] : sens().filter((x) => x !== path);
    setSens(next);
    const p = plan();
    await fetchPlan(p && target() !== p.sourceBranch ? target() : undefined, next);
  };
  const runCheck = async () => {
    setCheckError(undefined);
    setCheck(undefined);
    try {
      setCheck(await loopsApi().deliveryCheck(props.view.state.runId));
    } catch (e) {
      setCheckError(String((e as { message?: string }).message ?? e));
    }
  };
  const resolve = async (decision: "delivered" | "notDelivered" | "declined") => {
    setResolveError(undefined);
    try {
      const c = check();
      await loopsApi().resolveDelivery(props.view.state.runId, decision, decision === "delivered" ? (c?.delivered ? `${c.targetBranch} (${c.localCommit.slice(0, 12)})` : "confirmed by hand") : undefined);
      setCheck(undefined);
      setPushError(undefined);
      props.onDone();
    } catch (e) {
      setResolveError(String((e as { message?: string }).message ?? e));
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
              <div class="loops-interrupted" role="alert" data-testid="loops-delivering">
                <h4 class="loops-h2"><Icon icon={TriangleAlert} size={14} /> {t("loops.deliver.interrupted")}</h4>
                <p>{t("loops.deliver.underway")}</p>
                <Show when={pushError()}>{(m) => <p class="loops-hint" data-testid="loops-push-error">{t("loops.deliver.pushSaid", { text: m() })}</p>}</Show>
                <div class="loops-row">
                  <Button size="sm" variant="secondary" icon={Search} onClick={() => void runCheck()}>{t("loops.deliver.check")}</Button>
                  <span class="loops-hint">{t("loops.deliver.checkHint")}</span>
                </div>
                <Show when={check()}>
                  {(c) => <p class="loops-note" role="status" data-testid="loops-check">{c().delivered ? t("loops.deliver.checkYes", { branch: c().targetBranch, commit: c().localCommit.slice(0, 12) }) : c().remoteCommit ? t("loops.deliver.checkOther", { branch: c().targetBranch, commit: c().remoteCommit!.slice(0, 12) }) : t("loops.deliver.checkNo", { branch: c().targetBranch })}</p>}
                </Show>
                <Show when={checkError()}>{(m) => <p class="loops-error" role="alert">{t("loops.deliver.checkFailed", { text: m() })}</p>}</Show>
                <div class="loops-row">
                  <Button size="sm" variant="secondary" data-autofocus onClick={() => void resolve("notDelivered")} title={t("loops.deliver.didNotTip")}>{t("loops.deliver.didNot")}</Button>
                  <Button size="sm" variant="secondary" onClick={() => void resolve("delivered")}>{t("loops.deliver.didHappen")}</Button>
                  <Button size="sm" variant="ghost" onClick={() => void resolve("declined")}>{t("loops.deliver.decline")}</Button>
                </div>
                <Show when={resolveError()}>{(m) => <p class="loops-error" role="alert">{m()}</p>}</Show>
              </div>
            </Show>
            <div class="loops-row">
              <Button variant="primary" icon={SendHorizontal} disabled={!props.canDeliver || props.view.state.delivering !== null} title={why() || undefined} aria-describedby={why() ? "loops-deliver-why" : undefined} onClick={() => void show()}>{t("loops.deliver.button")}</Button>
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
                <dt>{t("loops.confirm.remote")}</dt>
                <dd data-testid="loops-confirm-remote">
                  <ul class="loops-env" role="list">
                    <For each={p().remoteUrls}>{(u) => <li><code class="loops-mono">{p().remote}: {u}</code></li>}</For>
                  </ul>
                  <Show when={p().remoteUrls.length > 1}><span class="loops-hint" data-testid="loops-confirm-multi">{t("loops.confirm.manyUrls", { n: p().remoteUrls.length })}</span></Show>
                </dd>
                <dt>{t("loops.confirm.signoff")}</dt><dd data-testid="loops-confirm-signoff">{p().signedOffBy}</dd>
                <dt>{t("loops.confirm.stat")}</dt><dd data-testid="loops-confirm-stat">{t("loops.confirm.statValue", { files: p().diffstat.files, plus: p().diffstat.insertions, minus: p().diffstat.deletions })}</dd>
              </dl>
              <h4 class="loops-h2">{t("loops.confirm.files")}</h4>
              <ul class="loops-files" role="list" data-testid="loops-confirm-files">
                <For each={p().files}>{(f) => <li><span class="loops-filestatus" data-status={f.status}>{t(STATUS_WORD[f.status])}</span> <code class="loops-mono">{f.path}</code></li>}</For>
              </ul>
              <Show when={p().files.length === 0}><p class="loops-error" role="alert">{t("loops.confirm.noFiles")}</p></Show>
              <Show when={p().blocked.length}>
                <p class="loops-note" role="note" data-testid="loops-confirm-blocked"><Icon icon={TriangleAlert} size={14} /> {t("loops.confirm.blocked", { files: p().blocked.join(", ") })}</p>
              </Show>
              <Show when={p().sensitive.length}>
                <fieldset class="loops-trust" data-testid="loops-confirm-sensitive">
                  <legend><Icon icon={ShieldAlert} size={14} /> {t("loops.confirm.sensitiveTitle")}</legend>
                  <p class="loops-hint">{t("loops.confirm.sensitiveDesc")}</p>
                  <For each={p().sensitive}>{(f) => <Checkbox checked={sens().includes(f)} disabled={busy()} onChange={(c) => void toggleSensitive(f, c)} label={t("loops.confirm.sensitiveInclude", { file: f })} />}</For>
                </fieldset>
              </Show>
              <Show when={p().unsigned || p().hooksSkipped}>
                <p class="loops-note" role="note" data-testid="loops-confirm-unsigned">{t("loops.confirm.unsigned")}</p>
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
