import { createMemo, For, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import type { ServerView } from "../../ipc/servers";
import { setToolWindow } from "../../platform/rail";
import type { WidgetProps } from "../../platform/widgets";
import { Button, EmptyState, ProgressBar, Server, StatusDot } from "../../ui-kit";
import { loaded, loadServers, servers } from "../servers/store";
import { cardState, formatPct, latest, level, STATE_TONE } from "./logic";
import { healthOf, watchServer } from "./store";
import "./console.css";

/** One line of the card: it watches its server while it is on the Dashboard, and stops when the Dashboard is left. */
function Row(props: { view: ServerView }) {
  watchServer(props.view.cfg.id);
  const h = () => healthOf(props.view.cfg.id);
  const state = () => cardState(props.view, h());
  const n = () => latest(h()?.samples ?? []);
  return (
    <li class="srvc-wrow" data-state={state()}>
      <StatusDot tone={STATE_TONE[state()]} size={8} label={t(`srvc.state.${state()}` as const)} />
      <span class="srvc-wrow__name ui-truncate">{props.view.cfg.name}</span>
      <Show when={n()} fallback={<span class="srvc-wrow__state">{t(`srvc.state.${state()}` as const)}</span>}>
        {(m) => (
          <span class="srvc-wrow__bars">
            <span class="srvc-wrow__bar" data-level={level(m().cpu)}>
              <ProgressBar size="sm" value={m().cpu ?? 0} tone={level(m().cpu)} aria-label={t("srvc.cpu")} />
              <span class="ui-tnum">{formatPct(m().cpu)}</span>
            </span>
            <span class="srvc-wrow__bar" data-level={level(m().mem)}>
              <ProgressBar size="sm" value={m().mem ?? 0} tone={level(m().mem)} aria-label={t("srvc.mem")} />
              <span class="ui-tnum">{formatPct(m().mem)}</span>
            </span>
          </span>
        )}
      </Show>
    </li>
  );
}

/** Dashboard card: the machines you added, with CPU and memory. Reads them (read-only, every 30 s) only while the Dashboard is on screen. */
export default function HealthWidget(props: WidgetProps) {
  onMount(() => void loadServers());
  const shown = createMemo(() => servers().filter((s) => s.cfg.enabled).slice(0, props.size === "s" ? 3 : props.size === "m" ? 5 : 10));
  return (
    <Show when={loaded()}>
      <Show
        when={shown().length > 0}
        fallback={
          <EmptyState
            size="sm"
            icon={Server}
            title={t("srvc.empty.title")}
            description={t("srvc.empty.desc")}
            action={
              <Button size="sm" variant="secondary" onClick={() => setToolWindow("left", "servers")}>
                {t("srvc.widget.open")}
              </Button>
            }
          />
        }
      >
        <ul class="srvc-wlist">
          <For each={shown()}>{(v) => <Row view={v} />}</For>
        </ul>
      </Show>
    </Show>
  );
}
