import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import type { UninstallOutcome, UninstallPlan } from "../../ipc/serversConsole";
import type { ServerView } from "../../ipc/servers";
import { Button, Check, CircleAlert, Dialog, Icon, Input, Lock, Skeleton, Trash2, TriangleAlert } from "../../ui-kit";
import { formatKb, nameMatches, totalKb, uninstallGate } from "./logic";
import { pollNow } from "./store";

type Phase = "loading" | "plan" | "running" | "done" | "failed";
const messageOf = (e: unknown): string => (e as { message?: string } | null)?.message ?? String(e);

/**
 * Uninstall: a read-only plan first, then a destructive step that needs the plan's one-time code, the server's name typed exactly and a real
 * click. Your repositories are never listed, and Claude Code's own folder only goes when you tick it.
 */
export function UninstallDialog(props: { server: ServerView; open: boolean; onClose: () => void }) {
  const id = () => props.server.cfg.id;
  const [phase, setPhase] = createSignal<Phase>("loading");
  const [plan, setPlan] = createSignal<UninstallPlan | undefined>(undefined);
  const [typed, setTyped] = createSignal("");
  const [claude, setClaude] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [outcome, setOutcome] = createSignal<UninstallOutcome | undefined>(undefined);
  const [now, setNow] = createSignal(Date.now());
  const [showChildren, setShowChildren] = createSignal(false);

  // the clock of the confirmation: it runs while the dialog is open, so "expired" and "Make a new plan" appear by themselves
  createEffect(() => {
    if (!props.open) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });

  const load = async () => {
    setPhase("loading");
    setError(undefined);
    setTyped("");
    try {
      setPlan(await ipc.serversConsole.uninstallPlan(id()));
      setNow(Date.now());
      setClaude(false);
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
        setClaude(false);
        setOutcome(undefined);
        setPlan(undefined);
        void load();
      },
    ),
  );

  const gate = createMemo(() => uninstallGate(plan(), typed(), now()));
  const typedOk = () => !!plan() && nameMatches(typed(), plan()!.serverName);

  const run = async (e: MouseEvent) => {
    const p = plan();
    if (!p || gate() !== "ok") return;
    // the click itself is the gesture: a script that calls `.click()` is not trusted
    const trusted = e.isTrusted;
    setPhase("running");
    setError(undefined);
    try {
      setOutcome(await ipc.serversConsole.uninstallRun(id(), p.nonce, typed(), claude(), trusted));
      setPhase("done");
    } catch (err) {
      setError(messageOf(err));
      setPhase("failed");
    } finally {
      void pollNow(id());
    }
  };

  const existing = (p: UninstallPlan) => p.items.filter((i) => i.paths.some((x) => x.exists));

  return (
    <Dialog
      open={props.open}
      onClose={() => phase() !== "running" && props.onClose()}
      closeOnBackdrop={false}
      closeOnEscape={phase() !== "running"}
      hideClose={phase() === "running"}
      role="alertdialog"
      size="md"
      class="srvc-uninstall"
      title={t("srvc.un.title", { name: props.server.cfg.name })}
      description={t("srvc.un.desc")}
      footer={
        <>
          <Show when={(phase() === "plan" && gate() === "expired") || (phase() === "failed" && !!plan())}>
            <Button variant="secondary" onClick={() => void load()}>
              {phase() === "failed" ? t("srvc.un.failedAgain") : t("srvc.un.again")}
            </Button>
          </Show>
          <span class="srvc-footer__sep" />
          <Button variant="secondary" disabled={phase() === "running"} onClick={props.onClose} data-autofocus>
            {phase() === "done" || phase() === "failed" ? t("srvc.close") : t("srvc.cancel")}
          </Button>
          <Show when={phase() === "plan" || phase() === "running"}>
            <Button variant="danger" icon={Trash2} loading={phase() === "running"} disabled={gate() !== "ok"} onClick={(e) => void run(e)}>
              {t("srvc.un.run")}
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
          <div aria-busy="true" aria-label={t("srvc.un.looking")}>
            <Skeleton height={16} />
            <Skeleton height={16} width="70%" />
          </div>
        </Show>

        <Show when={plan() && phase() !== "loading" && phase() !== "done"}>
          {(_) => {
            const p = () => plan()!;
            return (
              <>
                <p class="srvc-note">{t("srvc.un.home", { home: p().home })}</p>
                <ul class="srvc-items">
                  <For each={existing(p())}>
                    {(it) => (
                      <li class="srvc-item" data-optional={it.optional ? "" : undefined}>
                        <Show
                          when={it.optional}
                          fallback={
                            <span class="srvc-item__check" aria-hidden="true">
                              <Icon icon={Trash2} size={14} />
                            </span>
                          }
                        >
                          <input id={`un-claude-${id()}`} type="checkbox" class="srvc-item__box" checked={claude()} disabled={phase() === "running" || !!it.repoConflict} onChange={(e) => setClaude(e.currentTarget.checked)} />
                        </Show>
                        <label for={it.optional ? `un-claude-${id()}` : undefined} class="srvc-item__body">
                          <span class="srvc-item__name">{t(`srvc.un.item.${it.item}` as const)}</span>
                          <span class="srvc-item__paths">
                            {it.paths.filter((x) => x.exists).map((x) => (x.isLink ? t("srvc.un.link", { path: x.path }) : x.path)).join("  ")}
                          </span>
                          <Show when={it.optional}>
                            <span class="srvc-item__warn">{t("srvc.un.claudeWarn")}</span>
                          </Show>
                          <Show when={it.repoConflict}>
                            {(r) => <span class="srvc-item__warn" role="status">{t("srvc.un.repoConflict", { path: r() })}</span>}
                          </Show>
                        </label>
                        <span class="srvc-item__size ui-tnum">{formatKb(it.paths.reduce((n, x) => n + (x.exists ? (x.kb ?? 0) : 0), 0))}</span>
                      </li>
                    )}
                  </For>
                </ul>
                <Show when={p().children.length > 0}>
                  <button type="button" class="srvc-linkbtn" aria-expanded={showChildren()} onClick={() => setShowChildren(!showChildren())}>
                    {showChildren() ? t("srvc.un.hideInside") : t("srvc.un.showInside")}
                  </button>
                  <Show when={showChildren()}>
                    <ul class="srvc-children">
                      <For each={p().children}>
                        {(c) => (
                          <li>
                            <span>{c.name}</span>
                            <span class="ui-tnum">{formatKb(c.kb)}</span>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Show>
                </Show>
                <p class="srvc-note srvc-note--keep">
                  <Icon icon={Lock} size={14} />
                  <span>{t("srvc.un.keeps")}</span>
                </p>
                <Show when={p().blocked}>
                  {(why) => (
                    <p class="srvc-callout" data-tone="warn" role="status">
                      <Icon icon={TriangleAlert} size={16} />
                      <span>{why()}</span>
                    </p>
                  )}
                </Show>
                <Show when={!p().blocked && gate() !== "nothing"}>
                  <div class="srvc-confirm">
                    <label for={`un-name-${id()}`}>{t("srvc.un.typeName", { name: p().serverName })}</label>
                    <Input id={`un-name-${id()}`} value={typed()} onInput={(e) => setTyped(e.currentTarget.value)} autocomplete="off" spellcheck={false} disabled={phase() === "running"} invalid={typed().length > 0 && !typedOk() && typed().length >= p().serverName.length} placeholder={p().serverName} />
                    <span class="srvc-note">{gate() === "expired" ? t("srvc.un.expired") : t("srvc.un.total", { size: formatKb(totalKb(p(), claude())) })}</span>
                  </div>
                </Show>
              </>
            );
          }}
        </Show>

        <Show when={phase() === "done"}>
          <p class="srvc-callout" data-tone="ok" role="status">
            <Icon icon={Check} size={16} />
            <span>{t("srvc.un.done", { n: outcome()?.removed.length ?? 0 })}</span>
          </p>
          <ul class="srvc-children">
            <For each={outcome()?.removed ?? []}>{(r) => <li><span>{r}</span></li>}</For>
          </ul>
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
