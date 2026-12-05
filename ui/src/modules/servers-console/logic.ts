// Pure helpers of the Servers console: what a card says, how a number is shown, when an action may be confirmed.
import type { HealthSample, HealthView, StopCode, UninstallPlan, UpdatePlan } from "../../ipc/serversConsole";
import type { ServerStatus, ServerView } from "../../ipc/servers";

export type StateId = "ready" | "needsSetup" | "needsSignIn" | "hostKeyChanged" | "hostKeyUnknown" | "unreachable" | "failing" | "disabled" | "unchecked" | "jailed";
export type StateTone = "ok" | "warn" | "danger" | "neutral" | "info";

const STOP_STATE: Record<StopCode, StateId> = {
  needs_sign_in: "needsSignIn",
  host_key_unknown: "hostKeyUnknown",
  host_key: "hostKeyUnknown",
  host_key_changed: "hostKeyChanged",
  unreachable: "unreachable",
  failing: "failing",
  jailed: "jailed",
};

const ERROR_STATE: Record<string, StateId> = {
  auth: "needsSignIn",
  host_key_unknown: "hostKeyUnknown",
  host_key: "hostKeyUnknown",
  host_key_changed: "hostKeyChanged",
  jailed: "jailed",
};

export const STATE_TONE: Record<StateId, StateTone> = {
  ready: "ok",
  needsSetup: "warn",
  needsSignIn: "warn",
  hostKeyChanged: "danger",
  hostKeyUnknown: "warn",
  unreachable: "danger",
  failing: "danger",
  disabled: "neutral",
  unchecked: "neutral",
  jailed: "neutral",
};

/** The one pill on a card. A poller that stopped is the freshest word; then the last probe; then what the probe found. */
export function cardState(view: ServerView, health: HealthView | undefined): StateId {
  if (!view.cfg.enabled) return "disabled";
  if (health?.stopped) return STOP_STATE[health.stopped];
  const st = view.status;
  if (!st) return "unchecked";
  if (!st.reachable) return (st.error && ERROR_STATE[st.error.code]) || "unreachable";
  return st.ready ? "ready" : "needsSetup";
}

/** States where nothing is asked of the server until the person acts. */
export const needsPerson = (s: StateId): boolean => s === "needsSignIn" || s === "hostKeyChanged" || s === "hostKeyUnknown" || s === "unreachable" || s === "failing";

export type Level = "ok" | "warn" | "danger";
/** Use of a resource in percent: calm below 75, a warning from 75, alarming from 90. Colour is never the only signal (the number is shown). */
export const level = (pct: number | null | undefined): Level => (pct == null ? "ok" : pct >= 90 ? "danger" : pct >= 75 ? "warn" : "ok");

const pct = (used: number | null, total: number | null): number | null => (used != null && total != null && total > 0 && used <= total ? (used * 100) / total : null);

export interface Series {
  cpu: number[];
  mem: number[];
  disk: number[];
}

/** The sparkline values: only the samples that have the metric, oldest first. */
export function series(samples: readonly HealthSample[]): Series {
  const take = (f: (s: HealthSample) => number | null) => samples.map(f).filter((n): n is number => n != null && Number.isFinite(n));
  return {
    cpu: take((s) => s.cpuPct),
    mem: take((s) => pct(s.memUsedKb, s.memTotalKb)),
    disk: take((s) => pct(s.diskUsedKb, s.diskTotalKb)),
  };
}

export interface Latest {
  cpu: number | null;
  mem: number | null;
  disk: number | null;
  memUsedKb: number | null;
  memTotalKb: number | null;
  diskUsedKb: number | null;
  diskTotalKb: number | null;
  load: [number, number, number] | null;
  uptimeS: number | null;
}

/** The newest reading, as numbers the card shows. */
export function latest(samples: readonly HealthSample[]): Latest | undefined {
  const s = samples[samples.length - 1];
  if (!s) return undefined;
  return {
    cpu: s.cpuPct,
    mem: pct(s.memUsedKb, s.memTotalKb),
    disk: pct(s.diskUsedKb, s.diskTotalKb),
    memUsedKb: s.memUsedKb,
    memTotalKb: s.memTotalKb,
    diskUsedKb: s.diskUsedKb,
    diskTotalKb: s.diskTotalKb,
    load: s.load1 != null && s.load5 != null && s.load15 != null ? [s.load1, s.load5, s.load15] : null,
    uptimeS: s.uptimeS,
  };
}

/** `12.4 GB` from KiB (binary units, one decimal from 10 GB down, none above). */
export function formatKb(kb: number | null | undefined): string {
  if (kb == null || !Number.isFinite(kb) || kb < 0) return "-";
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let v = kb;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 || i === 0 ? Math.round(v) : Number(v.toFixed(1))} ${units[i]}`;
}

export const formatPct = (n: number | null | undefined): string => (n == null || !Number.isFinite(n) ? "-" : `${Math.round(n)}%`);

export interface Uptime {
  days: number;
  hours: number;
  minutes: number;
}

export function uptimeParts(s: number | null | undefined): Uptime | undefined {
  if (s == null || !Number.isFinite(s) || s < 0) return undefined;
  return { days: Math.floor(s / 86400), hours: Math.floor((s % 86400) / 3600), minutes: Math.floor((s % 3600) / 60) };
}

/** How the agent files on the server relate to the version of this IDE. */
export type FilesState = "none" | "current" | "pending" | "behind";
export function filesState(health: HealthView | undefined, status: ServerStatus | undefined): FilesState {
  const cur = health?.info?.agentCurrent ?? null;
  const bundleOk = !!status?.bundle.ok;
  if (!cur && !bundleOk && !(health?.info?.bundles.length ?? 0)) return "none";
  if (bundleOk && (cur === null || cur === status?.bundle.version)) return "current";
  // this version's folder is there, but `current` still points at another one: the update only has to switch
  if (bundleOk) return "pending";
  return "behind";
}

/** The delay of the next poll message: the backend's own pace, bounded, and never a busy loop. */
export const boundedDelay = (nextInMs: number | null | undefined, fallbackMs = 30_000): number => {
  const n = nextInMs == null || !Number.isFinite(nextInMs) ? fallbackMs : nextInMs;
  return Math.min(120_000, Math.max(1_000, n));
};

/** The typed name matches exactly (surrounding spaces ignored; case matters, like the backend). */
export const nameMatches = (typed: string, name: string): boolean => typed.trim() === name && name.length > 0;

export type UninstallGate = "ok" | "blocked" | "expired" | "name" | "nothing";
/** What stands between the person and the destructive button. */
export function uninstallGate(plan: UninstallPlan | undefined, typed: string, now: number): UninstallGate {
  if (!plan) return "nothing";
  if (plan.blocked) return "blocked";
  if (now >= plan.expiresMs) return "expired";
  if (!plan.items.some((i) => !i.optional && i.paths.some((p) => p.exists))) return "nothing";
  return nameMatches(typed, plan.serverName) ? "ok" : "name";
}

export const totalKb = (plan: UninstallPlan, includeOptional: boolean): number =>
  plan.items.filter((i) => includeOptional || !i.optional).reduce((n, i) => n + i.paths.reduce((m, p) => m + (p.exists ? (p.kb ?? 0) : 0), 0), 0);

/** The update can be started: the plan says nothing is in the way. */
export const canUpdate = (plan: UpdatePlan | undefined): boolean => !!plan && plan.verdict === "update" && !plan.blocked;
/** A rollback is offered when the server keeps a previous version and nothing is in the way. */
export const canRollBack = (plan: UpdatePlan | undefined): boolean => !!plan && !!plan.previous && plan.running === 0 && plan.remoteSidecars === 0;

export const STOP_HINT_KEY: Record<StopCode, string> = {
  needs_sign_in: "srvc.stop.needsSignIn",
  host_key_unknown: "srvc.stop.hostKeyUnknown",
  host_key: "srvc.stop.hostKey",
  host_key_changed: "srvc.stop.hostKeyChanged",
  unreachable: "srvc.stop.unreachable",
  failing: "srvc.stop.failing",
  jailed: "srvc.stop.jailed",
};
