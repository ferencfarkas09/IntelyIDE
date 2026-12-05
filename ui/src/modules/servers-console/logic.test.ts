import { describe, expect, it } from "vitest";
import type { HealthSample, HealthView, UninstallPlan, UpdatePlan } from "../../ipc/serversConsole";
import type { ServerStatus, ServerView } from "../../ipc/servers";
import { boundedDelay, canRollBack, canUpdate, cardState, filesState, formatKb, formatPct, latest, level, nameMatches, needsPerson, series, totalKb, uninstallGate, uptimeParts } from "./logic";

const status = (over: Partial<ServerStatus> = {}): ServerStatus => ({ reachable: true, node: { ok: true }, claude: {}, git: {}, bundle: { ok: true, version: "1.1.1" }, sdk: { ok: true }, ready: true, checkedAt: "x", ...over });
const view = (over: Partial<ServerView> = {}, enabled = true): ServerView => ({ cfg: { id: "a", name: "A", destination: "a", root: "~/work", maxAgents: 2, enabled }, status: status(), running: 0, state: "connected", passwordStored: false, warnings: [], ...over });
const health = (over: Partial<HealthView> = {}): HealthView => ({ id: "a", samples: [], info: null, stopped: null, error: null, visible: true, nextInMs: 30000, ...over });
const sample = (over: Partial<HealthSample> = {}): HealthSample => ({ tsMs: 1, cpuPct: 10, load1: 1, load5: 2, load15: 3, memTotalKb: 1000, memUsedKb: 500, swapTotalKb: null, swapUsedKb: null, diskTotalKb: 100, diskUsedKb: 90, uptimeS: 90061, ...over });

describe("cardState", () => {
  it("says what a person has to do, the freshest word first", () => {
    expect(cardState(view(), undefined)).toBe("ready");
    expect(cardState(view({ status: status({ ready: false }) }), undefined)).toBe("needsSetup");
    expect(cardState(view({ status: undefined }), undefined)).toBe("unchecked");
    expect(cardState(view({}, false), health({ stopped: "needs_sign_in" }))).toBe("disabled");
    expect(cardState(view(), health({ stopped: "needs_sign_in" }))).toBe("needsSignIn");
    expect(cardState(view(), health({ stopped: "host_key_changed" }))).toBe("hostKeyChanged");
    expect(cardState(view(), health({ stopped: "host_key" }))).toBe("hostKeyUnknown");
    expect(cardState(view(), health({ stopped: "unreachable" }))).toBe("unreachable");
    const down = (code: string) => view({ status: status({ reachable: false, ready: false, error: { code, message: "m" } }) });
    expect(cardState(down("auth"), undefined)).toBe("needsSignIn");
    expect(cardState(down("host_key_changed"), undefined)).toBe("hostKeyChanged");
    expect(cardState(down("refused"), undefined)).toBe("unreachable");
  });

  it("knows which states ask for a person instead of a timer", () => {
    for (const s of ["needsSignIn", "hostKeyChanged", "hostKeyUnknown", "unreachable", "failing"] as const) expect(needsPerson(s)).toBe(true);
    for (const s of ["ready", "needsSetup", "disabled", "unchecked", "jailed"] as const) expect(needsPerson(s)).toBe(false);
  });
});

describe("numbers", () => {
  it("levels: calm, warning from 75, alarm from 90", () => {
    expect([level(0), level(74.9), level(75), level(89.9), level(90), level(null)]).toEqual(["ok", "ok", "warn", "warn", "danger", "ok"]);
  });

  it("formats sizes, percentages and uptime", () => {
    expect([formatKb(0), formatKb(512), formatKb(1536), formatKb(16 * 1024 * 1024), formatKb(150 * 1024 * 1024), formatKb(null), formatKb(-1)]).toEqual(["0 KB", "512 KB", "1.5 MB", "16 GB", "150 GB", "-", "-"]);
    expect([formatPct(12.4), formatPct(99.6), formatPct(null), formatPct(NaN)]).toEqual(["12%", "100%", "-", "-"]);
    expect(uptimeParts(90061)).toEqual({ days: 1, hours: 1, minutes: 1 });
    expect(uptimeParts(59)).toEqual({ days: 0, hours: 0, minutes: 0 });
    expect(uptimeParts(null)).toBeUndefined();
    expect(uptimeParts(-5)).toBeUndefined();
  });

  it("series keeps only readings that have the metric, latest takes the newest", () => {
    const s = [sample({ cpuPct: 5 }), sample({ cpuPct: null, memTotalKb: null }), sample({ cpuPct: 15, memUsedKb: 750 })];
    expect(series(s)).toEqual({ cpu: [5, 15], mem: [50, 75], disk: [90, 90, 90] });
    const n = latest(s)!;
    expect([n.cpu, n.mem, n.disk, n.load]).toEqual([15, 75, 90, [1, 2, 3]]);
    expect(latest([])).toBeUndefined();
    // a used value above the total is not a percentage
    expect(series([sample({ memUsedKb: 2000 })]).mem).toEqual([]);
  });

  it("paces the next question on the backend's word, bounded", () => {
    expect([boundedDelay(30000), boundedDelay(5), boundedDelay(9e9), boundedDelay(null), boundedDelay(NaN)]).toEqual([30000, 1000, 120000, 30000, 30000]);
  });
});

describe("the agent files", () => {
  it("compares the folder `current` points at with this IDE's version", () => {
    const info = (agentCurrent: string | null, bundles: string[]) => ({ os: null, osName: null, kernel: null, arch: null, ncpu: null, agentCurrent, bundles });
    expect(filesState(health({ info: info("1.1.1", ["1.1.1"]) }), status())).toBe("current");
    expect(filesState(health({ info: info("1.1.0", ["1.1.0", "1.1.1"]) }), status())).toBe("pending");
    expect(filesState(health({ info: info("1.1.0", ["1.1.0"]) }), status({ bundle: { ok: false } }))).toBe("behind");
    expect(filesState(undefined, status({ bundle: { ok: false } }))).toBe("none");
  });
});

describe("the destructive step", () => {
  const plan = (over: Partial<UninstallPlan> = {}): UninstallPlan => ({
    serverId: "a",
    serverName: "Build server",
    home: "/home/me",
    items: [
      { item: "intely", optional: false, paths: [{ path: "~/.intely", exists: true, isLink: false, kb: 100 }], repoConflict: null },
      { item: "claude_state", optional: true, paths: [{ path: "~/.claude", exists: true, isLink: false, kb: 50 }], repoConflict: null },
    ],
    children: [],
    running: 0,
    remoteSidecars: 0,
    nonce: "n",
    expiresMs: 1000,
    blocked: null,
    ...over,
  });

  it("needs the exact name, an unexpired plan and nothing in the way", () => {
    expect(uninstallGate(undefined, "x", 0)).toBe("nothing");
    expect(uninstallGate(plan(), "", 0)).toBe("name");
    expect(uninstallGate(plan(), "build server", 0)).toBe("name");
    expect(uninstallGate(plan(), "  Build server ", 0)).toBe("ok");
    expect(uninstallGate(plan(), "Build server", 1000)).toBe("expired");
    expect(uninstallGate(plan({ blocked: "runs" }), "Build server", 0)).toBe("blocked");
    expect(uninstallGate(plan({ items: [{ item: "claude_state", optional: true, paths: [{ path: "~/.claude", exists: true, isLink: false, kb: 1 }], repoConflict: null }] }), "Build server", 0)).toBe("nothing");
    expect(nameMatches("", "")).toBe(false);
  });

  it("totals only what would be removed: the optional folder only when ticked", () => {
    expect(totalKb(plan(), false)).toBe(100);
    expect(totalKb(plan(), true)).toBe(150);
  });
});

describe("the update", () => {
  const p = (over: Partial<UpdatePlan> = {}): UpdatePlan => ({ appVersion: "1.1.1", current: "1.1.0", previous: "1.0.0", installed: [], verdict: "update", files: 1, bytes: 1, planId: "x", running: 0, remoteSidecars: 0, claudePin: null, claudeManaged: false, claudeWillChange: false, blocked: null, ...over });
  it("starts only when the plan says nothing is in the way; rolls back only when idle and a previous version exists", () => {
    expect(canUpdate(p())).toBe(true);
    expect(canUpdate(p({ blocked: "busy" }))).toBe(false);
    expect(canUpdate(p({ verdict: "downgrade" }))).toBe(false);
    expect(canUpdate(undefined)).toBe(false);
    expect(canRollBack(p())).toBe(true);
    expect(canRollBack(p({ previous: null }))).toBe(false);
    expect(canRollBack(p({ running: 1 }))).toBe(false);
    expect(canRollBack(p({ remoteSidecars: 1 }))).toBe(false);
  });
});
