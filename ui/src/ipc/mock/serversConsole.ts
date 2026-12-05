import type { AuditView, HealthSample, HealthView, HostInfo, ServersConsoleIpc, UninstallPlan, UpdateEvent, UpdatePlan, UpdateStepName } from "../serversConsole";

export interface MockConsoleOptions {
  /** Pause of an update step in ms; 0 answers at once (default 300). */
  stepMs?: number;
}

export interface MockConsoleHandle extends ServersConsoleIpc {
  /** The next update fails at this step (the server stays as it was). */
  failUpdateAt(step: UpdateStepName | undefined): void;
  /** Pretend that the record of changes is damaged (at line 3) or fine again. */
  setAuditDamaged(damaged: boolean): void;
  /** Pretend that a repository folder lies inside Claude Code's folder on every server. */
  setRepoConflict(path: string | null): void;
  /** Pretend that runs use a server (an update and an uninstall wait). */
  setBusy(id: string, n: number): void;
  /** What the poller was asked, for the tests: `[id, kind]`. */
  readonly calls: [string, string][];
}

const NOW = Date.parse("2026-10-10T08:00:00.000Z");
const STEP_MS = 30_000;
const KB = 1024;
const GB = 1024 * 1024;

/** A smooth, deterministic series: the same server always draws the same line. */
function series(seed: number, base: number, wobble: number, n = 60): number[] {
  return Array.from({ length: n }, (_, i) => Math.max(1, Math.min(99, base + Math.sin((i + seed) / 4.2) * wobble + Math.sin((i * seed) / 9) * wobble * 0.4)));
}

const INFO: Record<string, HostInfo> = {
  "build-server": { os: "Linux", osName: "Ubuntu 24.04.1 LTS", kernel: "6.8.0-45-generic", arch: "x86_64", ncpu: 32, agentCurrent: "1.1.1", bundles: ["1.1.0", "1.1.1"] },
  "gpu-box": { os: "Linux", osName: "Debian GNU/Linux 12 (bookworm)", kernel: "6.1.0-25-amd64", arch: "x86_64", ncpu: 16, agentCurrent: "1.0.0", bundles: ["1.0.0"] },
};

const SHAPE: Record<string, { cpu: number; mem: number; disk: number; total: number; up: number }> = {
  "build-server": { cpu: 46, mem: 62, disk: 41, total: 128 * GB, up: 18 * 86_400 + 5 * 3600 },
  "gpu-box": { cpu: 14, mem: 38, disk: 83, total: 64 * GB, up: 3 * 86_400 + 40 * 60 },
};

function samples(id: string): HealthSample[] {
  const s = SHAPE[id];
  if (!s) return [];
  const seed = [...id].reduce((n, c) => n + c.charCodeAt(0), 0) % 17;
  const cpu = series(seed, s.cpu, 14);
  const mem = series(seed + 3, s.mem, 4);
  return cpu.map((c, i) => ({
    tsMs: NOW - (59 - i) * STEP_MS,
    cpuPct: Math.round(c * 10) / 10,
    load1: Math.round((c / 100) * (INFO[id]?.ncpu ?? 8) * 10) / 10,
    load5: Math.round((s.cpu / 100) * (INFO[id]?.ncpu ?? 8) * 10) / 10,
    load15: Math.round((s.cpu / 100) * (INFO[id]?.ncpu ?? 8) * 9) / 10,
    memTotalKb: s.total,
    memUsedKb: Math.round((s.total * mem[i]) / 100),
    swapTotalKb: 4 * GB,
    swapUsedKb: 200 * KB,
    diskTotalKb: 1024 * GB,
    diskUsedKb: Math.round((1024 * GB * s.disk) / 100),
    uptimeS: s.up + i * 30,
  }));
}

/** In-memory console for the browser dev server, the tests and the screenshots. Deterministic. */
export function createMockServersConsole(opts: MockConsoleOptions = {}): MockConsoleHandle {
  const stepMs = opts.stepMs ?? 300;
  const views = new Map<string, number>();
  const busy = new Map<string, number>();
  const versions = new Map<string, { current: string | null; previous: string | null }>([
    ["build-server", { current: "1.1.0", previous: "1.0.0" }],
    ["gpu-box", { current: "1.0.0", previous: null }],
  ]);
  const subs = new Set<(e: UpdateEvent) => void>();
  const calls: [string, string][] = [];
  let failAt: UpdateStepName | undefined;
  let damaged: [number, string] | null = null;
  let conflict: string | null = null;
  let nonce = 0;
  const APP = "1.1.1";
  const pause = (ms: number) => (ms <= 0 ? Promise.resolve() : new Promise<void>((r) => setTimeout(r, ms)));
  const reject = (code: string, message: string) => Promise.reject({ code, message });
  const known = (id: string) => id in SHAPE || id === "old-box";

  const view = (id: string, force = false): HealthView => {
    const visible = (views.get(id) ?? 0) > 0;
    if (id === "old-box") return { id, samples: [], info: null, stopped: "unreachable", error: { code: "refused", message: "The connection was refused", hint: "Check the SSH target and your network or VPN." }, visible, nextInMs: null };
    const v = versions.get(id);
    const info = INFO[id] ? { ...INFO[id], agentCurrent: v?.current ?? null } : null;
    return { id, samples: samples(id), info, stopped: null, error: null, visible, nextInMs: force || visible ? 30_000 : null };
  };

  const emit = (id: string, step: UpdateStepName, state: UpdateEvent["state"], message: string) => subs.forEach((cb) => cb({ id, step, state, message }));

  return {
    calls,
    failUpdateAt: (s) => void (failAt = s),
    setBusy: (id, n) => void busy.set(id, n),
    setAuditDamaged: (d) => void (damaged = d ? [3, "sequence"] : null),
    setRepoConflict: (p) => void (conflict = p),
    async auditStatus(): Promise<AuditView> {
      return { entries: damaged ? 0 : 12, damaged };
    },
    async auditReset(trusted): Promise<AuditView> {
      if (!trusted) return reject("gesture", "the damaged record is only set aside by a click of yours in the app");
      if (!damaged) return reject("auditIntact", "the record of changes is not damaged; nothing was set aside");
      damaged = null;
      return { entries: 1, damaged: null };
    },
    async healthVisible(id, visible) {
      calls.push([id, visible ? "show" : "hide"]);
      if (!known(id)) return reject("unknownServer", "this server is not in the list any more");
      views.set(id, Math.max(0, (views.get(id) ?? 0) + (visible ? 1 : -1)));
      return view(id);
    },
    async healthPoll(id, force) {
      calls.push([id, force ? "retry" : "poll"]);
      if (!known(id)) return reject("unknownServer", "this server is not in the list any more");
      return view(id, force);
    },
    async updatePlan(id): Promise<UpdatePlan> {
      if (!known(id) || id === "old-box") return reject("ssh", "The connection was refused");
      const v = versions.get(id)!;
      const verdict = v.current === APP ? "up_to_date" : "update";
      const running = busy.get(id) ?? 0;
      return {
        appVersion: APP,
        current: v.current,
        previous: v.previous,
        installed: [v.previous, v.current].filter((x): x is string => !!x),
        verdict,
        files: 14,
        bytes: 1_840_000,
        planId: `plan-${id}-${v.current}`,
        running,
        remoteSidecars: 0,
        claudePin: "2.1.332",
        claudeManaged: id === "build-server",
        claudeWillChange: id === "build-server",
        blocked: verdict === "up_to_date" ? "the server already runs this version" : running > 0 ? `${running} run(s) of this IDE use the server; the update waits until they are finished` : null,
      };
    },
    async updateApply(id, planId) {
      const v = versions.get(id);
      if (!v || planId !== `plan-${id}-${v.current}`) return reject("stale_plan", "the files or the server changed since the plan was shown; look at the plan again");
      if ((busy.get(id) ?? 0) > 0) return reject("busy", "runs of this IDE use the server; the update only runs when it is idle");
      const steps: [UpdateStepName, string][] = [
        ["check", "idle; checking the plan"],
        ["upload", "uploading 14 files (1797 KB)"],
        ["verify", "14 files verified, nothing else in the tree"],
        ["switch", `current is ${APP}`],
        ["sdk", "the Agent SDK is installed and verified"],
        ["claude", "installing the pinned Claude CLI beside the old one"],
        ["finish", `the server runs ${APP}`],
      ];
      for (const [step, message] of steps) {
        emit(id, step, "started", message);
        await pause(stepMs);
        if (failAt === step) {
          emit(id, step, "failed", `${step} failed (test)`);
          return reject(step === "verify" ? "verify" : "switch", `${step} failed (test)`);
        }
        emit(id, step, step === "sdk" ? "skipped" : "done", message);
      }
      versions.set(id, { current: APP, previous: v.current });
      return { from: v.current, to: APP, sdkInstalled: false, claudeInstalled: id === "build-server", claudeError: null };
    },
    async updateRollback(id) {
      const v = versions.get(id);
      if (!v?.previous) return reject("switch", "there is no previous version to go back to");
      versions.set(id, { current: v.previous, previous: v.current });
      return v.previous;
    },
    onUpdate(cb) {
      subs.add(cb);
      return () => void subs.delete(cb);
    },
    async uninstallPlan(id): Promise<UninstallPlan> {
      if (!known(id) || id === "old-box") return reject("ssh", "The connection was refused");
      const running = busy.get(id) ?? 0;
      nonce += 1;
      return {
        serverId: id,
        serverName: id === "gpu-box" ? "GPU box" : "Build server",
        home: "/home/me",
        items: [
          { item: "intely", optional: false, paths: [{ path: "~/.intely", exists: true, isLink: false, kb: 412_300 }], repoConflict: null },
          { item: "sdk", optional: false, paths: [{ path: "~/.local/share/IntelyIDE", exists: true, isLink: false, kb: 38_900 }, { path: "~/Library/Application Support/IntelyIDE", exists: false, isLink: false, kb: 0 }], repoConflict: null },
          { item: "claude_state", optional: true, paths: [{ path: "~/.claude", exists: true, isLink: false, kb: 8_120 }, { path: "~/.claude.json", exists: true, isLink: false, kb: 4 }], repoConflict: conflict },
        ],
        children: [
          { name: "1.1.0", kb: 61_200 },
          { name: "1.1.1", kb: 61_400 },
          { name: "claude-2.1.332", kb: 262_000 },
          { name: "node-v24.13.0-linux-x64", kb: 27_400 },
          { name: "shims", kb: 12 },
        ],
        running,
        remoteSidecars: 0,
        nonce: `nonce-${nonce}`,
        expiresMs: Date.now() + 300_000,
        blocked: running > 0 ? `${running} run(s) of this IDE use the server; stop them first` : null,
      };
    },
    async uninstallRun(id, n, typedName, _claude, trusted) {
      if (!trusted) return reject("gesture", "an uninstall is only done by a click of yours in the app");
      if (typedName.trim() !== (id === "gpu-box" ? "GPU box" : "Build server")) return reject("name", "the typed name is not the server's name");
      if (!n.startsWith("nonce-")) return reject("nonce", "the confirmation expired or was not issued for this server; look at the plan again");
      versions.set(id, { current: null, previous: null });
      return { removed: ["~/.intely", "~/.local/share/IntelyIDE"], absent: [] };
    },
  };
}
