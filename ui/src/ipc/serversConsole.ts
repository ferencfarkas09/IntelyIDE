import type { Unsubscribe } from "./index";
import { call, subscribe } from "./rpc";

/** One reading of a server (`servers_health_poll`). Every metric can be missing: a server without `/proc` still answers the disk. */
export interface HealthSample {
  tsMs: number;
  /** 0 to 100, from two samples of /proc/stat one second apart. */
  cpuPct: number | null;
  load1: number | null;
  load5: number | null;
  load15: number | null;
  memTotalKb: number | null;
  memUsedKb: number | null;
  swapTotalKb: number | null;
  swapUsedKb: number | null;
  diskTotalKb: number | null;
  diskUsedKb: number | null;
  uptimeS: number | null;
}

export interface HostInfo {
  os: string | null;
  osName: string | null;
  kernel: string | null;
  arch: string | null;
  ncpu: number | null;
  /** The version `~/.intely/current` points at, when there is one. */
  agentCurrent: string | null;
  /** Versions of the agent files on the server. */
  bundles: string[];
}

/** Why the poller stopped: it asks no more until Retry. */
export type StopCode = "needs_sign_in" | "host_key_unknown" | "host_key_changed" | "host_key" | "unreachable" | "failing" | "jailed";

export interface HealthView {
  id: string;
  /** The last 60 readings, oldest first. */
  samples: HealthSample[];
  info: HostInfo | null;
  stopped: StopCode | null;
  error: { code: string; message: string; hint?: string | null } | null;
  visible: boolean;
  /** ms until the next read; null when none is scheduled (hidden or stopped). */
  nextInMs: number | null;
}

export type UpdateVerdict = "up_to_date" | "update" | "downgrade" | "needs_setup" | "unknown";

export interface UpdatePlan {
  appVersion: string;
  current: string | null;
  previous: string | null;
  installed: string[];
  verdict: UpdateVerdict;
  files: number;
  bytes: number;
  /** Names exactly what was shown; the apply refuses when the files or the server changed since. */
  planId: string;
  running: number;
  remoteSidecars: number;
  claudePin: string | null;
  claudeManaged: boolean;
  claudeWillChange: boolean;
  /** null = it can be applied now. */
  blocked: string | null;
}

export type UpdateStepName = "check" | "upload" | "verify" | "switch" | "sdk" | "claude" | "finish";

export interface UpdateEvent {
  id: string;
  step: UpdateStepName;
  state: "started" | "done" | "skipped" | "failed" | "info";
  message: string;
}

export interface UpdateOutcome {
  from: string | null;
  to: string;
  sdkInstalled: boolean;
  claudeInstalled: boolean;
  claudeError: string | null;
}

export type UninstallItemId = "intely" | "sdk" | "claude_state";

export interface UninstallPlan {
  serverId: string;
  serverName: string;
  home: string;
  items: {
    item: UninstallItemId;
    optional: boolean;
    paths: { path: string; exists: boolean; isLink: boolean; kb: number | null }[];
    /** A repository folder of this server lies at, inside or around these paths: the item is never removed while that is so. */
    repoConflict: string | null;
  }[];
  children: { name: string; kb: number | null }[];
  running: number;
  remoteSidecars: number;
  /** One use, five minutes. */
  nonce: string;
  expiresMs: number;
  blocked: string | null;
}

export interface UninstallOutcome {
  removed: string[];
  absent: string[];
}

/** The record of changes to servers (`servers-audit.jsonl`): `damaged` is `[line, why]` while updates, rollbacks and uninstalls are paused. */
export interface AuditView {
  entries: number;
  damaged: [number, string] | null;
}

/**
 * The Servers console: machine health, update and uninstall. Every call here is a person's click or a visible card; no agent can reach it
 * (a static test keeps the Rust functions behind these commands away from the agent host and the sidecar).
 */
export interface ServersConsoleIpc {
  /** A card of this server is on screen (`true`) or gone (`false`). The backend decides whether anything is read. */
  healthVisible(id: string, visible: boolean): Promise<HealthView>;
  /** One poll step: reads only when the backend says it is due; `force` is the Retry button. */
  healthPoll(id: string, force: boolean): Promise<HealthView>;
  updatePlan(id: string): Promise<UpdatePlan>;
  updateApply(id: string, planId: string): Promise<UpdateOutcome>;
  /** Back to the previous version of the agent files; resolves with that version. */
  updateRollback(id: string): Promise<string>;
  onUpdate(cb: (e: UpdateEvent) => void): Unsubscribe;
  uninstallPlan(id: string): Promise<UninstallPlan>;
  /** `trusted` is `event.isTrusted` of the click. Rejects unless the name matches and the nonce is the plan's. */
  uninstallRun(id: string, nonce: string, typedName: string, includeClaudeState: boolean, trusted: boolean): Promise<UninstallOutcome>;
  /** Whether the record of changes is intact. */
  auditStatus(): Promise<AuditView>;
  /** Sets a damaged record aside (the old file is kept) and starts a new one. `trusted` is `event.isTrusted` of the click. */
  auditReset(trusted: boolean): Promise<AuditView>;
}

export function createTauriServersConsole(): ServersConsoleIpc {
  return {
    healthVisible: (id, visible) => call("servers_health_visible", { id, visible }),
    healthPoll: (id, force) => call("servers_health_poll", { id, force }),
    updatePlan: (id) => call("servers_update_plan", { id }),
    updateApply: (id, planId) => call("servers_update_apply", { id, planId }),
    updateRollback: (id) => call("servers_update_rollback", { id }),
    onUpdate: (cb) => subscribe<UpdateEvent>("servers:update", cb),
    uninstallPlan: (id) => call("servers_uninstall_plan", { id }),
    uninstallRun: (id, nonce, typedName, includeClaudeState, trusted) => call("servers_uninstall_run", { id, nonce, typedName, includeClaudeState, trusted }),
    auditStatus: () => call("servers_audit_status", {}),
    auditReset: (trusted) => call("servers_audit_reset", { trusted }),
  };
}
