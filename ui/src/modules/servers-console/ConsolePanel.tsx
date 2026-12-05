import { createMemo, createSignal, For, onMount, Show } from "solid-js";
import { ipc } from "../../ipc";
import type { AuditView } from "../../ipc/serversConsole";
import { t } from "../../i18n";
import type { ServerView } from "../../ipc/servers";
import { openSettings } from "../../platform/settings";
import { Badge, Button, CircleAlert, Dialog, EmptyState, Icon, RefreshCw, Server, Settings, Skeleton, StatusDot } from "../../ui-kit";
import { loaded, loadError, loadServers, servers } from "../servers/store";
import { MachineCard } from "./MachineCard";
import { UninstallDialog } from "./UninstallDialog";
import { UpdateDialog } from "./UpdateDialog";
import { cardState, formatPct, latest, level, needsPerson, STATE_TONE } from "./logic";
import { healthOf, pollNow } from "./store";
import "./console.css";

/** The overview row of one machine: state, CPU, memory, disk in one line. A click or Enter moves to its card. */
function OverviewRow(props: { view: ServerView; onPick: () => void }) {
  const h = () => healthOf(props.view.cfg.id);
  const state = () => cardState(props.view, h());
  const n = () => latest(h()?.samples ?? []);
  const cell = (pct: number | null | undefined) => (
    <td class="srvc-ov__num ui-tnum" data-level={level(pct)}>
      {formatPct(pct)}
    </td>
  );
  return (
    <tr class="srvc-ov__row" data-state={state()}>
      <th scope="row" class="srvc-ov__name">
        <button type="button" class="srvc-ov__btn" onClick={props.onPick} aria-label={t("srvc.ov.go", { name: props.view.cfg.name })}>
          <StatusDot tone={STATE_TONE[state()]} size={8} label={t(`srvc.state.${state()}` as const)} />
          <span class="ui-truncate">{props.view.cfg.name}</span>
        </button>
      </th>
      <td class="srvc-ov__state">{t(`srvc.state.${state()}` as const)}</td>
      {cell(n()?.cpu)}
      {cell(n()?.mem)}
      {cell(n()?.disk)}
    </tr>
  );
}

/** The Servers console: every machine at a glance, with CPU, memory and disk trends, and the actions that change a server. */
export default function ConsolePanel() {
  const [updating, setUpdating] = createSignal<string | undefined>(undefined);
  const [uninstalling, setUninstalling] = createSignal<string | undefined>(undefined);
  let grid: HTMLUListElement | undefined;
  const [audit, setAudit] = createSignal<AuditView | undefined>(undefined);
  const [confirming, setConfirming] = createSignal(false);
  const [auditError, setAuditError] = createSignal<string | undefined>(undefined);
  const lookAtAudit = () => void ipc.serversConsole.auditStatus().then(setAudit, () => setAudit(undefined));
  onMount(() => {
    void loadServers();
    lookAtAudit();
  });
  const setAside = async (e: MouseEvent) => {
    setAuditError(undefined);
    try {
      setAudit(await ipc.serversConsole.auditReset(e.isTrusted));
      setConfirming(false);
    } catch (err) {
      setAuditError((err as { message?: string } | null)?.message ?? String(err));
    }
  };

  const enabled = createMemo(() => servers().filter((s) => s.cfg.enabled));
  const summary = createMemo(() => {
    let ready = 0;
    let attention = 0;
    for (const v of enabled()) {
      const s = cardState(v, healthOf(v.cfg.id));
      if (s === "ready") ready += 1;
      else if (needsPerson(s) || s === "needsSetup") attention += 1;
    }
    return { ready, attention, total: enabled().length };
  });
  const find = (id: string | undefined) => servers().find((s) => s.cfg.id === id);

  const refreshAll = () => {
    for (const v of enabled()) {
      const s = cardState(v, healthOf(v.cfg.id));
      // a server that needs a person is retried on its own card, not by a button that touches every machine
      if (!needsPerson(s)) void pollNow(v.cfg.id);
    }
  };

  const cards = () => [...(grid?.querySelectorAll<HTMLElement>("[data-card]") ?? [])];
  const onKey = (e: KeyboardEvent) => {
    const keys = ["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp", "Home", "End"];
    const target = e.target as HTMLElement;
    if (!keys.includes(e.key) || !target.matches("[data-card]")) return;
    const list = cards();
    const at = list.indexOf(target);
    const cols = Math.max(1, Math.round((grid?.clientWidth ?? 1) / Math.max(1, target.offsetWidth)));
    const to = e.key === "Home" ? 0 : e.key === "End" ? list.length - 1 : e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1 : e.key === "ArrowDown" ? at + cols : at - cols;
    const next = list[Math.max(0, Math.min(list.length - 1, to))];
    if (next && next !== target) {
      e.preventDefault();
      next.focus();
    }
  };

  const pick = (id: string) => {
    const el = grid?.querySelector<HTMLElement>(`[data-card][data-id="${CSS.escape(id)}"]`);
    el?.focus();
    el?.scrollIntoView({ block: "nearest", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  };

  return (
    <section class="srvc" aria-label={t("srvc.name")}>
      <header class="srvc-head">
        <div class="srvc-head__title">
          <h2>{t("srvc.name")}</h2>
          <Show when={summary().total > 0}>
            <span class="srvc-head__sum">
              <Badge tone="ok" size="sm" numeric>{t("srvc.sum.ready", { n: summary().ready })}</Badge>
              <Show when={summary().attention > 0}>
                <Badge tone="warn" size="sm" numeric>{t("srvc.sum.attention", { n: summary().attention })}</Badge>
              </Show>
            </span>
          </Show>
        </div>
        <div class="srvc-head__actions">
          <Button size="sm" variant="secondary" icon={RefreshCw} onClick={refreshAll} disabled={summary().total === 0}>
            {t("srvc.refreshAll")}
          </Button>
          <Button size="sm" variant="ghost" icon={Settings} onClick={() => openSettings("servers")}>
            {t("srvc.settings")}
          </Button>
        </div>
      </header>

      <Show when={audit()?.damaged}>
        {(d) => (
          <div class="srvc-callout" data-tone="danger" role="alert">
            <Icon icon={CircleAlert} size={16} />
            <span>
              <strong>{t("srvc.audit.title")}</strong> {t("srvc.audit.body", { line: d()[0], why: d()[1] })}
            </span>
            <Button size="sm" variant="secondary" onClick={() => setConfirming(true)}>
              {t("srvc.audit.action")}
            </Button>
          </div>
        )}
      </Show>
      <Dialog
        open={confirming()}
        onClose={() => setConfirming(false)}
        role="alertdialog"
        size="sm"
        title={t("srvc.audit.confirmTitle")}
        description={t("srvc.audit.confirmBody")}
        footer={
          <>
            <Button variant="secondary" onClick={() => setConfirming(false)} data-autofocus>
              {t("srvc.cancel")}
            </Button>
            <Button variant="danger" onClick={(e) => void setAside(e)}>
              {t("srvc.audit.confirm")}
            </Button>
          </>
        }
      >
        <Show when={auditError()}>{(m) => <p class="srvc-callout" data-tone="danger" role="alert">{m()}</p>}</Show>
      </Dialog>

      <Show when={loaded()} fallback={<div class="srvc-loading" aria-busy="true"><Skeleton height={64} /><Skeleton height={64} /></div>}>
        <Show when={loadError()}>{(m) => <p class="srvc-callout" data-tone="danger" role="alert">{m()}</p>}</Show>
        <Show
          when={servers().length > 0}
          fallback={
            <EmptyState
              icon={Server}
              title={t("srvc.empty.title")}
              description={t("srvc.empty.desc")}
              action={
                <Button variant="primary" onClick={() => openSettings("servers")}>
                  {t("srvc.empty.add")}
                </Button>
              }
            />
          }
        >
          <Show when={servers().length > 1}>
            <table class="srvc-ov" aria-label={t("srvc.ov.aria")}>
              <thead>
                <tr>
                  <th scope="col">{t("srvc.ov.server")}</th>
                  <th scope="col">{t("srvc.ov.state")}</th>
                  <th scope="col" class="srvc-ov__num">{t("srvc.cpu")}</th>
                  <th scope="col" class="srvc-ov__num">{t("srvc.mem")}</th>
                  <th scope="col" class="srvc-ov__num">{t("srvc.disk")}</th>
                </tr>
              </thead>
              <tbody>
                <For each={servers()}>{(v) => <OverviewRow view={v} onPick={() => pick(v.cfg.id)} />}</For>
              </tbody>
            </table>
          </Show>

          <ul class="srvc-grid" ref={grid} onKeyDown={onKey} aria-label={t("srvc.grid.aria")}>
            <For each={servers()}>
              {(v) => (
                <MachineCard view={v} onUpdate={() => setUpdating(v.cfg.id)} onUninstall={() => setUninstalling(v.cfg.id)} />
              )}
            </For>
          </ul>
        </Show>
      </Show>

      <Show when={find(updating())}>{(v) => <UpdateDialog server={v()} open onClose={() => { setUpdating(undefined); lookAtAudit(); }} />}</Show>
      <Show when={find(uninstalling())}>{(v) => <UninstallDialog server={v()} open onClose={() => { setUninstalling(undefined); lookAtAudit(); }} />}</Show>
    </section>
  );
}
