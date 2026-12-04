import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import type { UpdateEvent, UpdateOutcome, UpdatePlan, UpdateStepName } from "../../ipc/serversConsole";
import type { ServerView } from "../../ipc/servers";
import { Button, Check, CircleAlert, Dialog, Icon, ProgressBar, Skeleton, Spinner, Undo2 } from "../../ui-kit";
import { canRollBack, canUpdate, formatKb } from "./logic";
import { pollNow } from "./store";

const STEPS: UpdateStepName[] = ["check", "upload", "verify", "switch", "sdk", "claude", "finish"];
type Phase = "loading" | "plan" | "running" | "done" | "failed";
type StepState = UpdateEvent["state"];

const messageOf = (e: unknown): string => (e as { message?: string } | null)?.message ?? String(e);

/** Update of the IDE's agent files on one server: look first, then one confirmed step, with progress and a way back. */
export function UpdateDialog(props: { server: ServerView; open: boolean; onClose: () => void }) {
  const id = () => props.server.cfg.id;
  const [phase, setPhase] = createSignal<Phase>("loading");
  const [plan, setPlan] = createSignal<UpdatePlan | undefined>(undefined);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [outcome, setOutcome] = createSignal<UpdateOutcome | undefined>(undefined);
  const [rolledTo, setRolledTo] = createSignal<string | undefined>(undefined);
  const [steps, setSteps] = createSignal<Partial<Record<UpdateStepName, { state: StepState; message: string }>>>({});

  const load = async () => {
    setPhase("loading");
    setError(undefined);
    try {
      setPlan(await ipc.serversConsole.updatePlan(id()));
      setPhase("plan");
    } catch (e) {
      setError(messageOf(e));
      setPhase("failed");
    }
  };

  createEffect(
    on(
      () => props.open,
      (open) => {
        if (!open) return;
        setOutcome(undefined);
        setRolledTo(undefined);
        setSteps({});
        void load();
      },
    ),
  );

  const off = ipc.serversConsole.onUpdate((e) => {
    if (e.id !== id() || phase() !== "running") return;
    setSteps((s) => ({ ...s, [e.step]: { state: e.state, message: e.message } }));
  });
  onCleanup(off);

  const apply = async () => {
    const p = plan();
    if (!p || !canUpdate(p)) return;
    setPhase("running");
    setSteps({});
    setError(undefined);
    try {
      setOutcome(await ipc.serversConsole.updateApply(id(), p.planId));
      setPhase("done");
    } catch (e) {
      setError(messageOf(e));
      setPhase("failed");
    } finally {
      void pollNow(id());
    }
  };

  const rollBack = async () => {
    setPhase("running");
    setError(undefined);
    try {
      setRolledTo(await ipc.serversConsole.updateRollback(id()));
      setPhase("done");
    } catch (e) {
      setError(messageOf(e));
      setPhase("failed");
    } finally {
      void pollNow(id());
    }
  };

  const doneCount = () => STEPS.filter((s) => ["done", "skipped"].includes(steps()[s]?.state ?? "")).length;
  const running = () => phase() === "running";

  return (
    <Dialog
      open={props.open}
      onClose={() => !running() && props.onClose()}
      closeOnBackdrop={!running()}
      closeOnEscape={!running()}
      hideClose={running()}
      size="md"
      title={t("srvc.upd.title", { name: props.server.cfg.name })}
      description={t("srvc.upd.desc")}
      footer={
        <>
          <Show when={phase() === "plan"}>
            <Show when={canRollBack(plan())}>
              <Button variant="ghost" icon={Undo2} onClick={() => void rollBack()}>
                {t("srvc.upd.rollback", { version: plan()!.previous! })}
              </Button>
            </Show>
            <span class="srvc-footer__sep" />
          </Show>
          <Button variant="secondary" disabled={running()} onClick={props.onClose}>
            {phase() === "done" || phase() === "failed" ? t("srvc.close") : t("srvc.cancel")}
          </Button>
          <Show when={phase() === "plan"}>
            <Button variant="primary" disabled={!canUpdate(plan())} data-autofocus onClick={() => void apply()}>
              {t("srvc.upd.start")}
            </Button>
          </Show>
          <Show when={phase() === "failed" && !plan()}>
            <Button variant="primary" onClick={() => void load()}>
              {t("srvc.try")}
            </Button>
          </Show>
        </>
      }
    >
      <div class="srvc-dialog" aria-live="polite">
        <Show when={phase() === "loading"}>
          <div aria-busy="true" aria-label={t("srvc.upd.looking")}>
            <Skeleton height={16} />
            <Skeleton height={16} width="60%" />
          </div>
        </Show>

        <Show when={plan() && (phase() === "plan" || phase() === "running" || phase() === "done" || phase() === "failed")}>
          {(_) => {
            const p = () => plan()!;
            return (
              <dl class="srvc-plan">
                <div>
                  <dt>{t("srvc.upd.now")}</dt>
                  <dd class="ui-tnum">{p().current ?? t("srvc.files.none")}</dd>
                </div>
                <div>
                  <dt>{t("srvc.upd.to")}</dt>
                  <dd class="ui-tnum">{p().appVersion}</dd>
                </div>
                <div>
                  <dt>{t("srvc.upd.files")}</dt>
                  <dd class="ui-tnum">{t("srvc.upd.filesOf", { n: p().files, size: formatKb(p().bytes / 1024) })}</dd>
                </div>
                <Show when={p().previous}>
                  <div>
                    <dt>{t("srvc.upd.kept")}</dt>
                    <dd class="ui-tnum">{p().previous}</dd>
                  </div>
                </Show>
                <Show when={p().claudePin}>
                  <div>
                    <dt>{t("srvc.upd.claude")}</dt>
                    <dd class="ui-tnum">{p().claudeManaged ? (p().claudeWillChange ? t("srvc.upd.claudeWill", { v: p().claudePin! }) : t("srvc.upd.claudeSame", { v: p().claudePin! })) : t("srvc.upd.claudeOwn")}</dd>
                  </div>
                </Show>
              </dl>
            );
          }}
        </Show>

        <Show when={phase() === "plan"}>
          <Show when={plan()?.blocked} fallback={<p class="srvc-note">{t("srvc.upd.safe")}</p>}>
            {(why) => (
              <p class="srvc-callout" data-tone="warn" role="status">
                <Icon icon={CircleAlert} size={16} />
                <span>{why()}</span>
              </p>
            )}
          </Show>
        </Show>

        <Show when={running() || phase() === "done" || (phase() === "failed" && Object.keys(steps()).length > 0)}>
          <Show when={!rolledTo()}>
            <ProgressBar aria-label={t("srvc.upd.progress")} value={(doneCount() / STEPS.length) * 100} tone={phase() === "failed" ? "danger" : phase() === "done" ? "ok" : "accent"} />
            <ol class="srvc-steps">
              <For each={STEPS}>
                {(s) => (
                  <li class="srvc-step" data-state={steps()[s]?.state ?? "pending"}>
                    <span class="srvc-step__icon" aria-hidden="true">
                      <Show when={steps()[s]?.state === "started"} fallback={<Show when={steps()[s]?.state === "done"}><Icon icon={Check} size={14} /></Show>}>
                        <Spinner size={14} />
                      </Show>
                      <Show when={steps()[s]?.state === "failed"}>
                        <Icon icon={CircleAlert} size={14} />
                      </Show>
                    </span>
                    <span class="srvc-step__name">{t(`srvc.upd.step.${s}` as const)}</span>
                    <Show when={steps()[s]?.message}>
                      <span class="srvc-step__msg">{steps()[s]!.message}</span>
                    </Show>
                  </li>
                )}
              </For>
            </ol>
          </Show>
        </Show>

        <Show when={phase() === "done"}>
          <p class="srvc-callout" data-tone="ok" role="status">
            <Icon icon={Check} size={16} />
            <span>
              {rolledTo() ? t("srvc.upd.rolledBack", { version: rolledTo()! }) : t("srvc.upd.done", { version: outcome()?.to ?? "" })}
              <Show when={outcome()?.claudeError}>
                {" "}
                {t("srvc.upd.claudeFailed", { why: outcome()!.claudeError! })}
              </Show>
            </span>
          </p>
        </Show>
        <Show when={phase() === "failed" && error()}>
          <p class="srvc-callout" data-tone="danger" role="alert">
            <Icon icon={CircleAlert} size={16} />
            <span>{error()}</span>
          </p>
        </Show>
      </div>
    </Dialog>
  );
}
