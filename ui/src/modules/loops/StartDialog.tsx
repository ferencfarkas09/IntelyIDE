import { createEffect, createMemo, createResource, createSignal, For, on, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { repos } from "../../store/workspace";
import { Button, Checkbox, Dialog, Select, TextArea, TriangleAlert, Icon } from "../../ui-kit";
import { loopsApi } from "./api";
import { MODE_CHOICES } from "./logic";
import { ScriptFacts } from "./ScriptFacts";
import type { ApprovalMode, LoopDef, LoopsError, ScriptTrustItem } from "./types";

/** The strictest of the user's setting and the loop's, as the engine computes it (a loop never reaches Bypass). */
export const narrowed = (user: ApprovalMode, loop: ApprovalMode): ApprovalMode => {
  const order: ApprovalMode[] = ["readOnly", "ask", "edit", "automatic", "bypass"];
  const m = order[Math.min(order.indexOf(user), order.indexOf(loop))];
  return m === "bypass" ? "automatic" : m;
};

/** Start a run: the repository, the inputs, the approval mode that results, and exactly what each script runs. */
export function StartDialog(props: { open: boolean; def: LoopDef | undefined; onClose: () => void; onStarted: (runId: string) => void }) {
  const [repoId, setRepoId] = createSignal<string | undefined>(undefined);
  const [values, setValues] = createSignal<Record<string, string>>({});
  const [trust, setTrust] = createSignal<ScriptTrustItem[]>([]);
  const [ticked, setTicked] = createSignal<Record<string, boolean>>({});
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [userMode] = createResource(() => props.open, async () => {
    try {
      return await loopsApi().userMode();
    } catch {
      return "ask" as ApprovalMode;
    }
  });
  createEffect(
    on(
      () => [props.open, props.def] as const,
      ([open, def]) => {
        if (!open || !def) return;
        setRepoId(repos()[0]?.id);
        setValues(Object.fromEntries(def.inputs.map((i) => [i.id, i.default ?? ""])));
        setTicked({});
        setError(undefined);
      },
    ),
  );
  // what a script is trusted as depends on the repository (the files its command starts), so the list follows the choice
  createEffect(
    on(
      () => [props.open, props.def, repoId()] as const,
      async ([open, def, repo]) => {
        if (!open || !def || !repo) return setTrust([]);
        try {
          setTrust(await loopsApi().needsTrust(def, repo));
        } catch {
          setTrust([]);
        }
        setTicked({});
      },
    ),
  );
  const missing = createMemo(() => (props.def?.inputs ?? []).some((i) => i.required && !(values()[i.id] ?? "").trim()));
  const allTicked = createMemo(() => trust().every((x) => ticked()[x.hash]));
  const mode = () => narrowed(userMode() ?? "ask", props.def?.approval ?? "ask");
  const start = async () => {
    if (!props.def || !repoId()) return;
    setBusy(true);
    setError(undefined);
    try {
      const id = await loopsApi().start(props.def, values(), repoId()!, trust().filter((x) => ticked()[x.hash]).map((x) => [x.nodeId, x.hash]));
      props.onStarted(id);
    } catch (e) {
      const err = e as LoopsError;
      if (err.code === "needsTrust" && err.detail) {
        try {
          setTrust(JSON.parse(err.detail) as ScriptTrustItem[]);
        } catch {
          /* keep the list */
        }
      }
      setError(err.message ?? String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={props.open} onClose={props.onClose} size="lg" title={t("loops.start.title", { name: props.def?.name || props.def?.id || "" })} description={t("loops.start.desc")} role="alertdialog"
      footer={
        <>
          <Button variant="secondary" onClick={props.onClose}>{t("loops.cancel")}</Button>
          <Button variant="primary" loading={busy()} disabled={!repoId() || missing() || !allTicked()} onClick={() => void start()}>{t("loops.start.go")}</Button>
        </>
      }>
      <div class="loops-start">
        <label class="loops-field"><span>{t("loops.start.repo")}</span>
          <Select<string> aria-label={t("loops.start.repo")} value={repoId()} placeholder={t("loops.start.noRepo")} options={repos().map((r) => ({ value: r.id, label: r.name }))} onChange={setRepoId} />
        </label>
        <For each={props.def?.inputs ?? []}>
          {(i) => (
            <label class="loops-field"><span>{i.label || i.id}{i.required ? " *" : ""}</span>
              <TextArea aria-label={i.label || i.id} rows={3} maxLength={i.maxChars} value={values()[i.id] ?? ""} onInput={(e) => setValues({ ...values(), [i.id]: e.currentTarget.value })} />
            </label>
          )}
        </For>
        <p class="loops-note" role="note" data-testid="loops-start-mode">
          {t("loops.start.mode", { user: t(`loops.mode.${userMode() ?? "ask"}` as MessageKey), loop: t(`loops.mode.${props.def?.approval ?? "ask"}` as MessageKey), result: t(`loops.mode.${mode()}` as MessageKey) })}
        </p>
        <Show when={trust().length}>
          <fieldset class="loops-trust" data-testid="loops-trust">
            <legend><Icon icon={TriangleAlert} size={14} /> {t("loops.trust.title")}</legend>
            <p class="loops-hint">{t("loops.trust.desc")}</p>
            <For each={trust()}>
              {(x) => (
                <div class="loops-trust__item">
                  <p><code>{x.nodeId}</code> <Show when={!x.firstTime}><span class="loops-changed">{t("loops.trust.changed")}</span></Show></p>
                  <ScriptFacts argv={x.argv} stdin={x.stdin} env={x.env} mode={x.mode} writes={x.writes} timeoutSecs={x.timeoutSecs} files={x.files} />
                  <p class="loops-hint">{t("loops.script.hash")} <code class="loops-mono ui-selectable">{x.hash}</code></p>
                  <Checkbox checked={!!ticked()[x.hash]} onChange={(c) => setTicked({ ...ticked(), [x.hash]: c })} label={t("loops.trust.confirm", { step: x.nodeId })} />
                </div>
              )}
            </For>
          </fieldset>
        </Show>
        <Show when={error()}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>
      </div>
    </Dialog>
  );
}

export { MODE_CHOICES };
