import type { LucideIcon } from "lucide-solid";
import { createSignal, onCleanup, Show } from "solid-js";
import { t } from "../../i18n";
import type { ServerView } from "../../ipc/servers";
import { Badge, Button, Cpu, Database, Icon, MemoryStick, RefreshCw, Server, Skeleton, Sparkline, StatusDot, Trash2, TriangleAlert, Unplug } from "../../ui-kit";
import { cardState, filesState, formatKb, formatPct, latest, level, needsPerson, series, STATE_TONE, STOP_HINT_KEY, uptimeParts, type Level } from "./logic";
import { healthOf, ioErrorOf, pollNow, watchServer } from "./store";

const TONE_OF: Record<Level, "ok" | "warn" | "danger"> = { ok: "ok", warn: "warn", danger: "danger" };

function Metric(props: { icon: LucideIcon; label: string; pct: number | null; detail?: string; values: number[]; unit?: string }) {
  const lv = () => level(props.pct);
  return (
    <div class="srvc-metric" data-level={lv()}>
      <div class="srvc-metric__head">
        <Icon icon={props.icon} size={14} />
        <span class="srvc-metric__label">{props.label}</span>
        <span class="srvc-metric__value ui-tnum">{formatPct(props.pct)}</span>
      </div>
      <Show when={props.values.length > 1} fallback={<div class="srvc-metric__flat" aria-hidden="true" />}>
        <Sparkline class="srvc-spark" values={props.values} width={120} height={28} tone={TONE_OF[lv()]} title={t("srvc.trend", { name: props.label, from: formatPct(props.values[0]), to: formatPct(props.values[props.values.length - 1]) })} />
      </Show>
      <Show when={props.detail}>
        <span class="srvc-metric__detail ui-tnum">{props.detail}</span>
      </Show>
    </div>
  );
}

export interface MachineCardProps {
  view: ServerView;
  onUpdate: () => void;
  onUninstall: () => void;
}

/** One machine: state pill, CPU / memory / disk with sparklines, uptime, OS and the agent files. Polls while it is on screen. */
export function MachineCard(props: MachineCardProps) {
  const id = () => props.view.cfg.id;
  const stop = watchServer(id());
  onCleanup(stop);
  const h = () => healthOf(id());
  const state = () => cardState(props.view, h());
  const now = () => latest(h()?.samples ?? []);
  const s = () => series(h()?.samples ?? []);
  const info = () => h()?.info;
  const [busy, setBusy] = createSignal(false);
  const refresh = async () => {
    if (busy()) return;
    setBusy(true);
    try {
      await pollNow(id());
    } finally {
      // one deliberate read at most every few seconds: the button is not a way to hammer a server
      setTimeout(() => setBusy(false), 4000);
    }
  };
  const up = () => uptimeParts(now()?.uptimeS);
  const files = () => filesState(h(), props.view.status);
  const problem = () => needsPerson(state());
  const error = () => h()?.error ?? undefined;
  const stopHint = () => (h()?.stopped ? t(STOP_HINT_KEY[h()!.stopped!] as "srvc.stop.needsSignIn") : undefined);
  const cores = () => info()?.ncpu;
  const osText = () => [info()?.osName ?? info()?.os, info()?.arch].filter(Boolean).join(" · ") || [props.view.status?.os, props.view.status?.arch].filter(Boolean).join(" · ");

  return (
    <li class="srvc-card" tabindex="0" data-card="" data-id={id()} data-state={state()} data-tone={STATE_TONE[state()]} aria-label={t("srvc.card.aria", { name: props.view.cfg.name, state: t(`srvc.state.${state()}` as const) })}>
      <header class="srvc-card__head">
        <span class="srvc-card__icon" aria-hidden="true">
          <Icon icon={Server} size={16} />
        </span>
        <div class="srvc-card__id">
          <h3 class="srvc-card__name">{props.view.cfg.name}</h3>
          <span class="srvc-card__dest">{props.view.cfg.port ? `${props.view.cfg.destination}:${props.view.cfg.port}` : props.view.cfg.destination}</span>
        </div>
        <Badge class="srvc-pill" tone={STATE_TONE[state()]} size="md">
          <StatusDot tone={STATE_TONE[state()]} size={6} pulse={state() === "unchecked" || (busy() && !problem())} />
          {t(`srvc.state.${state()}` as const)}
        </Badge>
      </header>

      <Show
        when={!problem()}
        fallback={
          <div class="srvc-alert" role="status">
            <Icon icon={state() === "unreachable" || state() === "failing" ? Unplug : TriangleAlert} size={16} />
            <div class="srvc-alert__text">
              <strong>{error()?.message ?? props.view.status?.error?.message ?? t(`srvc.state.${state()}` as const)}</strong>
              <Show when={stopHint()}>
                <span>{stopHint()}</span>
              </Show>
              <Show when={error()?.hint ?? props.view.status?.error?.hint}>
                {(hint) => <span class="srvc-alert__hint">{hint()}</span>}
              </Show>
            </div>
          </div>
        }
      >
        <Show
          when={now()}
          fallback={
            <div class="srvc-loading" aria-busy={state() !== "disabled"} aria-label={t("srvc.reading")}>
              <Show when={ioErrorOf(id())} fallback={<><Skeleton height={14} /><Skeleton height={28} /><Skeleton height={14} width="70%" /></>}>
                {(m) => <span class="srvc-io">{m()}</span>}
              </Show>
            </div>
          }
        >
          {(n) => (
            <div class="srvc-metrics">
              <Metric icon={Cpu} label={t("srvc.cpu")} pct={n().cpu} values={s().cpu} detail={n().load ? t("srvc.load", { l1: n().load![0].toFixed(2), l5: n().load![1].toFixed(2), l15: n().load![2].toFixed(2), cores: cores() ?? "?" }) : undefined} />
              <Metric icon={MemoryStick} label={t("srvc.mem")} pct={n().mem} values={s().mem} detail={n().memTotalKb ? t("srvc.of", { used: formatKb(n().memUsedKb), total: formatKb(n().memTotalKb) }) : undefined} />
              <Metric icon={Database} label={t("srvc.disk")} pct={n().disk} values={s().disk} detail={n().diskTotalKb ? t("srvc.of", { used: formatKb(n().diskUsedKb), total: formatKb(n().diskTotalKb) }) : undefined} />
            </div>
          )}
        </Show>
      </Show>

      <dl class="srvc-facts">
        <Show when={osText()}>
          <div>
            <dt>{t("srvc.os")}</dt>
            <dd>{osText()}</dd>
          </div>
        </Show>
        <Show when={up()}>
          {(u) => (
            <div>
              <dt>{t("srvc.uptime")}</dt>
              <dd class="ui-tnum">{u().days > 0 ? t("srvc.up.dh", { d: u().days, h: u().hours }) : u().hours > 0 ? t("srvc.up.hm", { h: u().hours, m: u().minutes }) : t("srvc.up.m", { m: u().minutes })}</dd>
            </div>
          )}
        </Show>
        <Show when={props.view.status?.reachable || info()}>
          <div>
            <dt>{t("srvc.files")}</dt>
            <dd>
              <span class="ui-tnum">{info()?.agentCurrent ?? props.view.status?.bundle.version ?? t("srvc.files.none")}</span>
              <Show when={files() === "behind" || files() === "pending"}>
                <Badge tone="info" size="sm" class="srvc-files__badge">{t(files() === "behind" ? "srvc.files.behind" : "srvc.files.pending")}</Badge>
              </Show>
            </dd>
          </div>
        </Show>
        <Show when={props.view.status?.claude.version}>
          <div>
            <dt>{t("srvc.claude")}</dt>
            <dd class="ui-tnum">{props.view.status?.claude.version}</dd>
          </div>
        </Show>
        <Show when={props.view.running > 0}>
          <div>
            <dt>{t("srvc.runs")}</dt>
            <dd class="ui-tnum">{t("srvc.runsOf", { n: props.view.running, max: props.view.cfg.maxAgents })}</dd>
          </div>
        </Show>
      </dl>

      <footer class="srvc-card__actions">
        <Button size="sm" variant="secondary" icon={RefreshCw} loading={busy() && !problem()} onClick={() => void refresh()} aria-label={t(problem() ? "srvc.retryAria" : "srvc.refreshAria", { name: props.view.cfg.name })}>
          {problem() ? t("srvc.retry") : t("srvc.refresh")}
        </Button>
        <Show when={props.view.status?.reachable}>
          <Button size="sm" variant="secondary" onClick={props.onUpdate} aria-label={t("srvc.updateAria", { name: props.view.cfg.name })}>
            {t("srvc.update")}
          </Button>
        </Show>
        <span class="srvc-card__sep" />
        <Show when={props.view.status?.reachable}>
          <Button size="sm" variant="ghost" icon={Trash2} class="srvc-danger" onClick={props.onUninstall} aria-label={t("srvc.uninstallAria", { name: props.view.cfg.name })}>
            {t("srvc.uninstall")}
          </Button>
        </Show>
      </footer>
    </li>
  );
}

