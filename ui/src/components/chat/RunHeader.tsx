import { createSignal, For, onCleanup, onMount, Show, Suspense } from "solid-js";
import { execute } from "../../platform/commands";
import { revokeAcceptAll, revokeComputer, setComputerSurface, type AgentRow } from "../../store/agents";
import { foreignReason, isForeign } from "../../store/agentScope";
import { repoConfig } from "../../store/workspace";
import { providerName } from "../../modules/providers/catalog";
import { computerEnabled } from "../../modules/computer/toggle";
import { AccountChip } from "../../modules/accounts/AccountChip";
import { LocationChip } from "../../modules/servers/LocationChip";
import { ProviderMark } from "../../modules/providers/ProviderMark";
import { Badge, Ban, FileSearch, Globe, IconButton, RepoBadge, Rewind, ShieldAlert, ShieldCheck, Square, SquareTerminal, StatusDot, toast, Tooltip, X } from "../../ui-kit";
import { t, type MessageKey } from "../../i18n";
import { costLabel, effortChip, fmtTokens, modelLabel, platformTier, TIER_LABEL, TIER_TITLE, TIER_TONE } from "./format";
import { McpChip } from "./McpChip";
import { ModeChip } from "./ModeChip";
import { HeaderShare } from "../../modules/team/RunShare";
import { RunSlots } from "../RunSlots";
import { effectiveMode } from "./modes";

const STATUS_TEXT = { running: "chat.group.running", needsYou: "chat.group.needsYou", done: "chat.group.done", error: "chat.group.failed" } as const satisfies Record<AgentRow["status"], MessageKey>;
const STATUS_TONE = { running: "accent", needsYou: "warn", done: "ok", error: "danger" } as const;

/** The header shows a throttled or retrying turn as such, though the list still groups it under Running. */
function shownStatus(a: AgentRow): { text: string; tone: "accent" | "warn" | "ok" | "danger" } {
  if (a.status === "running" && a.throttle) return { text: a.throttle.state === "retrying" ? t("chat.throttle.retrying") : t("chat.throttle.throttled"), tone: "warn" };
  return { text: t(STATUS_TEXT[a.status]), tone: STATUS_TONE[a.status] };
}

/** A `.chat` box at most this wide or this tall shows the compact header and composer (`data-compact`), so the transcript keeps its room. */
export const COMPACT_WIDTH_PX = 520;
export const COMPACT_HEIGHT_PX = 600;

/**
 * Marks the `.chat` box around `anchor` as compact while it is narrow (three columns in a small window, panes side by side) or
 * short (stacked panes, a small window): `data-compact`, plus `data-narrow` when the width is the reason. An attribute and not a
 * container query, because a query on the height needs `container-type: size` on the box, which takes its size out of the layout.
 */
export function watchCompact(anchor: HTMLElement | undefined): void {
  const chat = anchor?.closest<HTMLElement>(".chat");
  if (!chat || typeof ResizeObserver === "undefined") return;
  const apply = () => {
    const w = chat.clientWidth;
    const h = chat.clientHeight;
    if (w <= 0 || h <= 0) return; // a hidden pane keeps what it had
    chat.toggleAttribute("data-compact", w <= COMPACT_WIDTH_PX || h <= COMPACT_HEIGHT_PX);
    chat.toggleAttribute("data-narrow", w <= COMPACT_WIDTH_PX);
  };
  apply();
  const ro = new ResizeObserver(apply);
  ro.observe(chat);
  onCleanup(() => ro.disconnect());
}

/** Two letters for the role tile: the first letters of the first two words, or the first two letters of one word. */
export function initials(name: string): string {
  const words = name.trim().split(/[\s_\-]+/).filter(Boolean);
  const pick = words.length > 1 ? words[0][0] + words[1][0] : (words[0] ?? "").slice(0, 2);
  return pick.toLocaleUpperCase();
}

export function RunHeader(props: { agent: AgentRow; stopping: boolean; onInterrupt: () => void; onRewind: () => void }) {
  const a = () => props.agent;
  const active = () => a().status === "running" || a().status === "needsYou";
  const roleName = () => (a().role === "auto" ? t("runs.role.auto") : a().role);
  // A run of another workspace is read-only: Rewind would overwrite folders this workspace does not hold.
  const foreign = () => isForeign(a().repoIds);
  // Rewind overwrites the working tree, so it needs a second click within a few seconds.
  const [armed, setArmed] = createSignal(false);
  let disarm: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(disarm));
  const rewind = () => {
    if (!armed()) {
      setArmed(true);
      disarm = setTimeout(() => setArmed(false), 4000);
      return;
    }
    clearTimeout(disarm);
    setArmed(false);
    props.onRewind();
  };
  let root: HTMLElement | undefined;
  onMount(() => watchCompact(root));
  return (
    <header ref={root} class="run-header" data-testid="run-header" data-bypass={effectiveMode(a()) === "bypass" ? "" : undefined}>
      <div class="run-header__top">
        <span class="run-header__role" title={t("chat.header.provider", { name: providerName(a().provider) })}>
          <span class="run-header__tile" aria-hidden="true">{initials(roleName())}</span>
        </span>
        {/* the compact header shows one line of the title: the tooltip has all of it (not a `title` attribute, the pane header owns that) */}
        <Tooltip label={a().title}>
          <h2 class="run-header__title">{a().title}</h2>
        </Tooltip>
        <span class="run-header__repos" role="group" aria-label={t("chat.header.scope")}>
          <For each={a().repoIds}>
            {(id) => (
              <Show when={repoConfig(id)} fallback={<Badge>{id}</Badge>}>
                {(r) => (
                  <>
                    <RepoBadge color={r().color} badge={r().badge} size={16} title={r().name} />
                    <Show when={a().repoIds.length <= 2}>
                      <span class="run-header__repo">{r().name}</span>
                    </Show>
                  </>
                )}
              </Show>
            )}
          </For>
        </span>
        <span class="run-header__state" data-tone={shownStatus(a()).tone}>
          <StatusDot tone={shownStatus(a()).tone} size={6} label={shownStatus(a()).text} />
          <span class="run-header__status">{shownStatus(a()).text}</span>
        </span>
        <span class="run-header__actions">
          {/* Slot for what other modules add to the header (the context ring of the token saver lands here). */}
          <Suspense>
            <RunSlots place="header" agent={a()} />
          </Suspense>
          <HeaderShare runId={a().agentId} />
          <IconButton icon={FileSearch} variant="secondary" label={t("chat.header.inspect")} tooltip={t("chat.header.inspectTip")} size="lg" onClick={() => void execute("inspector.open")} />
          <IconButton
            icon={Rewind}
            variant="secondary"
            label={armed() ? t("chat.header.confirmRewind") : t("chat.header.rewind")}
            tooltip={foreign() ? t("scope.rewindOff") : armed() ? t("chat.header.rewindArmedTip") : t("chat.header.rewindTip")}
            size="lg"
            disabled={active() || foreign()}
            onClick={rewind}
          />
          <Show when={active()}>
            <IconButton icon={Square} variant="secondary" label={t("chat.header.interrupt")} tooltip={t("chat.header.interruptTip")} size="lg" loading={props.stopping} onClick={props.onInterrupt} />
          </Show>
        </span>
      </div>
      <Show when={foreign()}>
        <p class="run-header__scope" role="note">{foreignReason(a().repoIds)}</p>
      </Show>
    </header>
  );
}

/**
 * What the run works with: the permission mode, the role, the model, the MCP servers, the surfaces it may use, the enforcement level
 * and what it has used so far. It stands under the message field, where the next message is written, so the header keeps one line.
 */
export function RunBar(props: { agent: AgentRow }) {
  const a = () => props.agent;
  const effort = () => effortChip(a());
  const cost = () => costLabel(a().usage, a().caps.usage);
  // the backend already caps the tier on Windows; the UI does too, so an older backend cannot show more than it may
  const tier = () => platformTier(a().enforcement);
  const tierTitle = () => {
    const sandbox = a().caps.sandbox;
    return sandbox.cap !== "yes" && sandbox.note ? t("chat.header.sandbox", { title: TIER_TITLE[tier()], note: sandbox.note }) : TIER_TITLE[tier()];
  };
  const roleName = () => (a().role === "auto" ? t("runs.role.auto") : a().role);
  const foreign = () => isForeign(a().repoIds);
  return (
    <div class="run-bar run-header__chips" role="group" aria-label={t("runs.panel.run")} data-testid="run-bar">
      <ModeChip agent={a()} />
      <span class="run-header__chip run-header__name">{roleName()}</span>
      <Show when={a().location}>{(id) => <LocationChip id={id()} />}</Show>
      <Show when={a().account}>{(id) => <AccountChip id={id()} />}</Show>
      <Show when={(a().delegates?.length ?? 0) > 0}>
        <span class="run-header__chip run-header__lead" title={t("runs.leadTip")}>{t("runs.leadChip", { model: modelLabel(a().model), count: a().delegates!.length })}</span>
      </Show>
      <span class="run-header__chip run-header__provider">
        <ProviderMark id={a().provider} size={14} />
        <Badge title={t("chat.header.providerBadge", { name: a().provider })}>{providerName(a().provider)}</Badge>
      </span>
      <span class="run-header__chip run-header__model">
        <Badge title={t("chat.header.modelBadge", { name: a().model })}>{modelLabel(a().model)}</Badge>
        <span aria-hidden="true">·</span>
        <Badge tone={effort().tone} title={effort().title}>
          {t("chat.header.effort", { text: effort().text })}
        </Badge>
      </span>
      <Show when={a().requested.ultracode}>
        <Badge tone="info" title={t("runpicker.chipTitle")}>
          {t("runpicker.chip")}
        </Badge>
      </Show>
      {/* "Allow everything for this session": visible as long as it holds, with a one-click revoke (Stop, a mode switch and the end of the
          session end it too) */}
      <Show when={a().acceptAll}>
        <span class="run-header__accept-all" role="status" data-testid="accept-all-chip">
          <Badge tone="warn" icon={ShieldAlert} title={t("modes.everything.chipTitle")} aria-label={t("modes.everything.chip")}>
            <span class="run-header__accept-all-text">{t("modes.everything.chip")}</span>
          </Badge>
          <IconButton
            icon={X}
            size="sm"
            variant="ghost"
            label={t("modes.everything.revoke")}
            tooltip={t("modes.everything.revoke")}
            data-testid="accept-all-revoke"
            onClick={() => void revokeAcceptAll(a().agentId).catch(() => toast.error(t("modes.everything.revokeFailed")))}
          />
        </span>
      </Show>
      {/* "Let this run use: Chrome / Terminal": visible as long as it holds, each part clickable to turn off, with a stop for both. The host moves its
          epoch first, so the turn-off is real at once; the session restarts without the tools at the next message. */}
      <Show when={a().computer}>
        {(c) => (
          <span class="run-header__computer" role="status" data-testid="computer-chip">
            <Badge tone="warn" icon={ShieldAlert} title={t("computer.chip.restart")}>
              {t("computer.chip", { what: [c().chrome ? t("computer.chip.chrome") : "", c().terminal ? t("computer.chip.terminal") : ""].filter(Boolean).join(" · ") })}
            </Badge>
            <Show when={c().chrome}>
              <IconButton icon={X} size="sm" variant="ghost" label={t("computer.chip.title", { what: t("computer.chip.chrome") })} tooltip={t("computer.chip.title", { what: t("computer.chip.chrome") })} data-testid="computer-off-chrome" onClick={() => void setComputerSurface(a().agentId, "chrome", false).catch(() => toast.error(t("computer.chip.stopFailed")))} />
            </Show>
            <Show when={c().terminal}>
              <IconButton icon={X} size="sm" variant="ghost" label={t("computer.chip.title", { what: t("computer.chip.terminal") })} tooltip={t("computer.chip.title", { what: t("computer.chip.terminal") })} data-testid="computer-off-terminal" onClick={() => void setComputerSurface(a().agentId, "terminal", false).catch(() => toast.error(t("computer.chip.stopFailed")))} />
            </Show>
            <IconButton icon={Ban} size="sm" variant="ghost" label={t("computer.chip.stop")} tooltip={t("computer.chip.stop")} data-testid="computer-revoke" onClick={() => void revokeComputer(a().agentId).catch(() => toast.error(t("computer.chip.stopFailed")))} />
          </span>
        )}
      </Show>
      {/* The same switches for a run that is already there: offered only while Settings > Computer use is on, for a local Claude run. A click here
          is the person's own; the host checks the rest and restarts the session with the tools when the run is idle. */}
      <Show when={computerEnabled() && !foreign() && !a().location && a().provider === "claude"}>
        <For each={[["chrome", Globe], ["terminal", SquareTerminal]] as const}>
          {([surface, icon]) => {
            const what = () => t(`computer.chip.${surface}`);
            const label = () => t("computer.chip.on", { what: what() });
            return (
              <Show when={!a().computer?.[surface]}>
                <IconButton
                  icon={icon}
                  size="sm"
                  variant="ghost"
                  label={label()}
                  tooltip={a().permission === "bypass" ? `${label()}. ${t("computer.switch.warnBypass")}` : label()}
                  data-testid={`computer-on-${surface}`}
                  onClick={() => void setComputerSurface(a().agentId, surface, true).catch(() => toast.error(t("computer.chip.onFailed", { what: what() })))}
                />
              </Show>
            );
          }}
        </For>
      </Show>
      <McpChip agent={a()} />
      <Tooltip label={tierTitle()}>
        <span class="run-header__tier" tabindex="0" role="note" aria-label={t("chat.header.enforcementAria", { tier: TIER_LABEL[tier()], title: tierTitle() })}>
          <Badge tone={TIER_TONE[tier()]} icon={ShieldCheck} variant="outline">
            <span class="run-header__tier-text">{t("chat.header.enforcement", { tier: TIER_LABEL[tier()] })}</span>
          </Badge>
        </span>
      </Tooltip>
      <span class="run-header__grow" />
      <span class="run-header__usage ui-tnum" title={cost().title}>
        <Show when={a().usage}>{(u) => (
            <span class="run-header__tokens">
              {t("chat.header.tokens", { input: fmtTokens(u().cumulative.inputTokens), output: fmtTokens(u().cumulative.outputTokens) })}
            </span>
          )}</Show>
        <span class="run-header__cost">{cost().text}</span>
      </span>
    </div>
  );
}
