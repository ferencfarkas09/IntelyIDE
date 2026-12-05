import type { Change, FileContents } from "../../bindings";
import type { FoundRow, HostKeyEntry, RepoRow, ServerCfg, ServerChanges, ServerDraft, ServersCapabilities, ServersIpc, ServerState, ServerStatus, ServerView, ServerWarning, SetupEvent, SetupOptions, SetupStepName, TransferDirection, TransferPlan, VerifyReport } from "../servers";

export interface MockServersOptions {
  /** Start with the three demo servers (default) or with none. */
  seed?: boolean;
  /** Pause of a check or a setup step in ms; 0 answers at once (default 350). */
  stepMs?: number;
}

export interface MockServersHandle extends ServersIpc {
  /** Pretend that `n` runs are live on a server. */
  setRunning(id: string, n: number): void;
  /** The next setup of the server fails at this step. */
  failSetupAt(step: SetupStepName | undefined): void;
  /** Force the state a card shows (needs sign-in, host key changed ...). */
  setState(id: string, state: ServerState): void;
  /** Pretend to be Windows (no passwords) or Unix. */
  setPlatform(platform: ServersCapabilities["platform"]): void;
  /** Show the known-hosts fallback warning on every card. */
  setWarnings(w: ServerWarning[]): void;
  /** The passwords the mock server accepts (default: only `correct horse`). */
  readonly accepted: Set<string>;
}

const FP_A = "SHA256:nThbg6kXUpJWGl7E1IGOCspRomTxdCARLviKw6E5SY8";
const FP_B = "SHA256:Xq1s0H2e6mJ3o2l9W4n0cV7b8d5tY1uZaP3rK6gFhEw";
const ART = `+--[ED25519 256]--+
|        .o.      |
|       .o++.     |
|      . =+*o.    |
|       o *o=.o   |
|      . S B.* .  |
|       . + O + . |
|      . . = = =  |
|       o . + O.o |
|        E   .=o+.|
+----[SHA256]-----+`;
const entry = (fp = FP_A): HostKeyEntry => ({ keyType: "ssh-ed25519", fingerprint: fp, randomart: ART });

const CHECKED_AT = "2026-10-10T08:00:00.000Z";
const STEPS: SetupStepName[] = ["probe", "prepare", "node", "bundle", "sdk", "claude", "verify"];

const READY: ServerStatus = {
  reachable: true,
  os: "linux",
  arch: "x64",
  home: "/home/me",
  node: { version: "v24.13.0", path: "/home/me/.intely/node/bin/node", ok: true },
  claude: { path: "/usr/local/bin/claude", version: "2.1.4", loggedIn: true },
  git: { path: "/usr/bin/git", version: "2.43.0" },
  bundle: { version: "1.1.1", ok: true },
  sdk: { ok: true, version: "0.3.287" },
  ready: true,
  checkedAt: CHECKED_AT,
};

const BARE: ServerStatus = {
  reachable: true,
  os: "linux",
  arch: "x64",
  home: "/home/x",
  node: { version: "v18.19.1", path: "/usr/bin/node", ok: false },
  claude: { loggedIn: null },
  git: { path: "/usr/bin/git", version: "2.34.1" },
  bundle: { ok: false },
  sdk: { ok: false, detail: "The Agent SDK is not installed." },
  ready: false,
  checkedAt: CHECKED_AT,
};

const UNREACHABLE: ServerStatus = {
  reachable: false,
  node: { ok: false },
  claude: {},
  git: {},
  bundle: { ok: false },
  sdk: { ok: false },
  ready: false,
  checkedAt: CHECKED_AT,
  error: { code: "hostKey", message: "Host key verification failed.", hint: "Connect once from a terminal so the host key is recorded: ssh old-box" },
};

const hostId = (c: Pick<ServerCfg, "destination" | "port">) => `${c.destination.split("@").pop()}:${c.port ?? 22}`;
const sum = (s: string) => [...s].reduce((n, c) => n + c.charCodeAt(0), 0);
const slug = (name: string) => name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "server";
const reject = (code: string, message: string) => Promise.reject({ code, message });

/** In-memory servers for the browser dev server and the tests. Deterministic: the same call always gives the same answer. */
export function createMockServers(opts: MockServersOptions = {}): MockServersHandle {
  const stepMs = opts.stepMs ?? 350;
  const cfgs: ServerCfg[] =
    opts.seed === false
      ? []
      : [
          { id: "build-server", name: "Build server", destination: "build1", root: "~/work", maxAgents: 6, enabled: true },
          { id: "gpu-box", name: "GPU box", destination: "dev@gpu.example.com", port: 2222, root: "~/work", maxAgents: 2, enabled: true },
          { id: "old-box", name: "Old box", destination: "old-box", root: "~/work", maxAgents: 2, enabled: true },
        ];
  const auths = new Map<string, "key" | "password">(opts.seed === false ? [] : [["gpu-box", "password"]]);
  const vault = new Set<string>(opts.seed === false ? [] : ["gpu-box"]);
  const forced = new Map<string, ServerState>();
  const trusted = new Map<string, string>(opts.seed === false ? [] : [["build1:22", FP_A], ["gpu.example.com:2222", FP_A]]);
  const accepted = new Set<string>(["correct horse"]);
  const changedHosts = new Set<string>();
  const forgotten = new Set<string>();
  let platform: ServersCapabilities["platform"] = "unix";
  let warnings: ServerWarning[] = [];
  const changedSubs = new Set<(id: string) => void>();
  const keys = new Map<string, string>();
  const statuses = new Map<string, ServerStatus>(opts.seed === false ? [] : [["build-server", READY], ["gpu-box", BARE], ["old-box", UNREACHABLE]]);
  const running = new Map<string, number>(opts.seed === false ? [] : [["build-server", 1]]);
  const cloned = new Map<string, Set<string>>();
  const setupSubs = new Set<(e: SetupEvent) => void>();
  const statusSubs = new Set<(id: string, s: ServerStatus) => void>();
  let failAt: SetupStepName | undefined;

  const pause = (ms: number) => (ms <= 0 ? Promise.resolve() : new Promise<void>((r) => setTimeout(r, ms)));
  const changed = (id: string) => changedSubs.forEach((cb) => cb(id));
  const stateOf = (id: string): ServerState => {
    const f = forced.get(id);
    if (f) return f;
    const st = statuses.get(id);
    return !st ? "unknown" : st.reachable ? "connected" : "unreachable";
  };
  const view = (cfg: ServerCfg): ServerView => ({
    cfg: { ...cfg, auth: auths.get(cfg.id) ?? "key" },
    state: stateOf(cfg.id),
    passwordStored: vault.has(cfg.id),
    hostKey: trusted.has(hostId(cfg)) ? { keyType: "ssh-ed25519", fingerprint: trusted.get(hostId(cfg))! } : null,
    warnings,
    ...(statuses.has(cfg.id) ? { status: statuses.get(cfg.id) } : {}),
    running: running.get(cfg.id) ?? 0,
  });
  const find = (id: string) => cfgs.find((c) => c.id === id);
  const missing = (id: string) => reject("notFound", `No server with the id ${id}.`);
  const emit = (e: SetupEvent) => setupSubs.forEach((cb) => cb(e));
  const publish = (id: string, s: ServerStatus) => (statuses.set(id, s), statusSubs.forEach((cb) => cb(id, s)));

  /** What a check finds today: a server that was set up is ready. */
  const check = (id: string): ServerStatus => statuses.get(id) ?? { ...BARE, checkedAt: CHECKED_AT };

  function validate(d: ServerDraft): void {
    const name = d.name.trim();
    if (!name) throw { code: "invalidName", message: "Give the server a name." };
    if (cfgs.some((c) => c.id !== d.id && c.name.toLowerCase() === name.toLowerCase())) throw { code: "duplicateName", message: `A server named ${name} already exists.` };
    const dest = d.destination.trim();
    if (!dest) throw { code: "invalidDestination", message: "Enter the SSH destination: a host from ~/.ssh/config, or user@host." };
    if (dest.startsWith("-") || /\s/.test(dest)) throw { code: "invalidDestination", message: "The SSH destination must not contain spaces or start with a dash." };
    if (d.port !== undefined && (!Number.isInteger(d.port) || d.port < 1 || d.port > 65535)) throw { code: "invalidPort", message: "The port must be between 1 and 65535." };
    if (!d.root.trim()) throw { code: "invalidRoot", message: "Enter the folder on the server that holds the repositories." };
    if (!Number.isInteger(d.maxAgents) || d.maxAgents < 1 || d.maxAgents > 64) throw { code: "invalidMaxAgents", message: "Max agents must be between 1 and 64." };
  }

  function stepPlan(options: SetupOptions, status: ServerStatus): { step: SetupStepName; skip?: string }[] {
    return STEPS.map((step) => {
      if (step === "node" && (!options.installNode || status.node.ok)) return { step, skip: status.node.ok ? `Node ${status.node.version} is already there.` : "Not selected." };
      if (step === "bundle" && (!options.installBundle || status.bundle.ok)) return { step, skip: status.bundle.ok ? "The agent bundle is up to date." : "Not selected." };
      if (step === "sdk" && (!options.installSdk || status.sdk.ok)) return { step, skip: status.sdk.ok ? "The Agent SDK is already installed." : "Not selected." };
      if (step === "claude" && (!options.installClaude || status.claude.path)) return { step, skip: status.claude.path ? "Claude Code is already installed." : "Not selected." };
      return { step };
    });
  }

  const STARTED: Record<SetupStepName, string> = {
    probe: "Connecting and reading the server",
    prepare: "Preparing ~/.intely",
    node: "Installing Node 24",
    bundle: "Uploading the agent bundle",
    sdk: "Installing the Agent SDK",
    claude: "Installing Claude Code",
    verify: "Checking the result",
  };

  return {
    accepted,
    setRunning: (id, n) => void running.set(id, n),
    setState: (id, state) => {
      forced.set(id, state);
      const cfg = find(id);
      if (cfg && state === "hostKeyChanged") changedHosts.add(hostId(cfg));
      changed(id);
    },
    setPlatform: (p) => void (platform = p),
    setWarnings: (w) => {
      warnings = w;
      cfgs.forEach((c) => changed(c.id));
    },
    failSetupAt: (step) => void (failAt = step),
    async list() {
      return cfgs.map(view);
    },
    async save(draft) {
      validate(draft);
      const base = { ...draft, name: draft.name.trim(), destination: draft.destination.trim(), root: draft.root.trim() };
      if (draft.id && find(draft.id)) {
        const i = cfgs.findIndex((c) => c.id === draft.id);
        cfgs[i] = { ...cfgs[i], ...base, id: draft.id };
        if (draft.auth) auths.set(draft.id, draft.auth);
        if (draft.identityFile === "") delete cfgs[i].identityFile;
        return { ...cfgs[i] };
      }
      let id = slug(base.name);
      for (let n = 2; find(id); n++) id = `${slug(base.name)}-${n}`;
      const cfg: ServerCfg = { ...base, id };
      cfgs.push(cfg);
      return { ...cfg };
    },
    async remove(id) {
      if (!find(id)) return missing(id);
      const live = running.get(id) ?? 0;
      if (live > 0) return reject("serverBusy", `${live} ${live === 1 ? "run is" : "runs are"} live on this server. Stop them first.`);
      cfgs.splice(cfgs.findIndex((c) => c.id === id), 1);
      statuses.delete(id);
      vault.delete(id);
      auths.delete(id);
      forced.delete(id);
    },
    async probe(id) {
      if (!find(id)) return missing(id);
      await pause(stepMs);
      const s = { ...check(id), checkedAt: CHECKED_AT };
      publish(id, s);
      return s;
    },
    async setup(id, options) {
      if (!find(id)) return missing(id);
      const before = check(id);
      const done = (step: SetupStepName, state: SetupEvent["state"], message: string) => emit({ id, step, state, message });
      for (const { step, skip } of stepPlan(options, before)) {
        if (skip) {
          done(step, "skipped", skip);
          continue;
        }
        done(step, "started", STARTED[step]);
        await pause(stepMs);
        if (!before.reachable || failAt === step) {
          failAt = undefined;
          if (!before.reachable) done(step, "failed", before.error?.message ?? "The server is not reachable.");
          else done(step, "failed", `${STARTED[step]} failed: the command exited with status 1.`);
          publish(id, check(id));
          return;
        }
        if (step === "node") done(step, "info", "Downloading node-v24.13.0-linux-x64.tar.xz");
        done(step, "done", step === "probe" ? `${before.os}/${before.arch}, ${before.home}` : "Done");
      }
      publish(id, { ...READY, os: before.os, arch: before.arch, home: before.home, git: before.git, claude: before.claude.path ? before.claude : { path: "/home/me/.local/bin/claude", version: "2.1.4", loggedIn: null }, ready: true });
    },
    async repos(id, repoIds) {
      const s = find(id);
      if (!s) return missing(id);
      await pause(stepMs / 2);
      return repoIds.map((rid): RepoRow => {
        const name = rid;
        const key = `dir:${name}`;
        const defaultPath = `${s.root}/${name}`;
        const mapped = s.repoPaths?.[key];
        const path = mapped ?? defaultPath;
        const there = mapped !== undefined || (id === "build-server" && sum(rid) % 3 !== 0) || cloned.get(id)?.has(rid) === true;
        const base = { repoId: rid, key, defaultPath, name, path, mapped: mapped !== undefined };
        return there ? { ...base, exists: true, isGit: true, branch: sum(rid) % 2 === 0 ? "main" : "develop", dirty: sum(rid) % 4 === 0, origin: `git@example.com:acme/${name}.git` } : { ...base, exists: false, isGit: false };
      });
    },
    async findRepos(id, repoIds) {
      const s = find(id);
      if (!s) return missing(id);
      await pause(stepMs);
      return repoIds.map((rid, i): FoundRow => ({
        repoId: rid,
        key: `dir:${rid}`,
        // the first is found once, the second twice, the others nowhere
        candidates: i === 0 ? [{ path: `/srv/apps/${rid}`, origin: `git@example.com:acme/${rid}.git` }] : i === 1 ? [{ path: `/home/me/code/${rid}` }, { path: `/opt/${rid}` }] : [],
      }));
    },
    async setRepoPath(id, key, path) {
      const s = find(id);
      if (!s) return missing(id);
      const next = { ...(s.repoPaths ?? {}) };
      if (path === null) delete next[key];
      else next[key] = path;
      s.repoPaths = next;
      return { ...s };
    },
    async clone(id, repoId) {
      if (!find(id)) return missing(id);
      await pause(stepMs);
      if (!check(id).reachable) return reject("unreachable", "The server is not reachable.");
      cloned.set(id, new Set([...(cloned.get(id) ?? []), repoId]));
    },
    async changes(id, repoId) {
      if (!find(id)) return missing(id);
      await pause(stepMs / 2);
      if (statuses.get(id)?.reachable === false) return reject("ssh", "Host key verification failed.");
      const change = (path: string, kind: Change["kind"], untracked = false): Change => ({ path, kind, indexStatus: " ", worktreeStatus: untracked ? "?" : "M", staged: false, partiallyStaged: false, guard: "ok", ...(untracked ? {} : {}) }) as Change;
      const changes = sum(repoId) % 3 === 0 ? [] : [change("src/server.ts", "modified"), change("src/routes/orders.ts", "modified"), change("docs/notes.md", "untracked", true)];
      const state: ServerChanges["state"] = sum(repoId) % 7 === 0 ? "notGit" : "ok";
      return { source: `server(${find(id)!.name})`, state, physical: `/home/me/work/${repoId}`, head: "0123456789abcdef0123456789abcdef01234567", branch: "main", detached: false, ahead: 0, behind: 0, origin: `git@example.com:acme/${repoId}.git`, changes: state === "ok" ? changes : [], total: state === "ok" ? changes.length : 0, truncated: false, updatedAtMs: Date.now() };
    },
    async file(id, _repoId, file) {
      if (!find(id)) return missing(id);
      await pause(stepMs / 2);
      return { path: file, original: "export const a = 1;\n", modified: "export const a = 2;\n", binary: false, tooLarge: false, guard: "ok", language: "typescript" } as FileContents;
    },
    async transferPlan(id, repoId, direction: TransferDirection): Promise<TransferPlan> {
      if (!find(id)) return missing(id);
      await pause(stepMs / 2);
      return { direction, files: [{ path: "src/server.ts", kind: "modified", untracked: false }, { path: "src/routes/orders.ts", kind: "modified", untracked: false }, { path: "docs/notes.md", kind: "untracked", untracked: true }], tracked: 2, untracked: 1, serverHead: "0123456789abcdef0123456789abcdef01234567", localHead: "0123456789abcdef0123456789abcdef01234567", sameOrigin: true, sameHead: true, destinationClean: sum(repoId) % 2 === 0, blocked: [], risky: [{ path: ".vscode/tasks.json", code: "editor" }], stat: [{ path: "src/server.ts", added: 3, deleted: 1, binary: false }, { path: "src/routes/orders.ts", added: 8, deleted: 2, binary: false }, { path: "docs/notes.md", added: 4, deleted: 0, binary: false }], bytes: 1200, patchId: "mock-plan", refusal: null };
    },
    async transferBring(id) {
      if (!find(id)) return missing(id);
      await pause(stepMs);
      return { files: 3, bytes: 1200 };
    },
    async transferSend(id) {
      if (!find(id)) return missing(id);
      await pause(stepMs);
      return { files: 3, bytes: 1200 };
    },
    async sshCommand(id) {
      const s = find(id);
      if (!s) return missing(id);
      return s.port ? `ssh -p ${s.port} ${s.destination}` : `ssh ${s.destination}`;
    },
    async capabilities() {
      return { platform, passwords: platform === "unix", keygen: true };
    },
    async detectKeys() {
      return { agent: true, keys: [{ path: "/home/me/.ssh/id_ed25519", name: "id_ed25519", keyType: "ssh-ed25519", fingerprint: FP_B }, { path: "/home/me/.ssh/id_rsa", name: "id_rsa", keyType: "ssh-rsa" }] };
    },
    async hostKeyScan(host, port) {
      await pause(stepMs / 2);
      if (host.includes("unreachable")) return reject("network", "No host key was received: connection timed out.");
      const saved = trusted.get(`${host}:${port}`);
      if (changedHosts.has(`${host}:${port}`) || (host.includes("changed") && !forgotten.has(`${host}:${port}`))) return { host, port, status: "changed", offered: [entry(FP_B)], saved: [{ keyType: "ssh-ed25519", fingerprint: FP_A }] };
      if (saved) return { host, port, status: "known", offered: [entry(saved)], saved: [{ keyType: "ssh-ed25519", fingerprint: saved }] };
      return { host, port, status: "unknown", offered: [entry()], saved: [] };
    },
    async hostKeyTrust(host, port, fingerprint) {
      if (changedHosts.has(`${host}:${port}`) || (host.includes("changed") && !forgotten.has(`${host}:${port}`))) return reject("hostKeyChanged", "The server's host key has changed. It cannot be trusted from here.");
      trusted.set(`${host}:${port}`, fingerprint);
      cfgs.filter((c) => hostId(c) === `${host}:${port}`).forEach((c) => changed(c.id));
    },
    async hostKeyForget(host, port, typed) {
      if (typed !== host) return reject("invalidRequest", "Type the host name exactly to confirm.");
      const old = trusted.get(`${host}:${port}`);
      trusted.delete(`${host}:${port}`);
      changedHosts.delete(`${host}:${port}`);
      forgotten.add(`${host}:${port}`);
      cfgs.filter((c) => hostId(c) === `${host}:${port}`).forEach((c) => (forced.delete(c.id), changed(c.id)));
      return old ? [old] : [FP_A];
    },
    async keygen(id, inSshDir) {
      if (!find(id)) return missing(id);
      await pause(stepMs / 2);
      const path = inSshDir ? `/home/me/.ssh/intelyide_${id}_ed25519` : `/home/me/.local/share/IntelyIDE/servers_keys/${id}/id_ed25519`;
      const pub = `ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoKeyDemoKeyDemoKeyDemoKeyDemoKeyDemoKey intelyide-${id}`;
      keys.set(id, pub);
      find(id)!.identityFile = path;
      return { path, publicKey: pub, fingerprint: FP_B, location: inSshDir ? "ssh" : "state" };
    },
    async keyInstall(id, password) {
      if (!find(id)) return missing(id);
      if (platform !== "unix") return reject("unsupportedPlatform", "Installing a key with a password needs macOS or Linux.");
      await pause(stepMs);
      if (!accepted.has(password)) return reject("auth", "ssh could not log in: Permission denied. One attempt was made; nothing was retried.");
    },
    async installCommand(id) {
      const s = find(id);
      if (!s) return missing(id);
      return `ssh${s.port ? ` -p ${s.port}` : ""} ${s.destination} "umask 077; mkdir -p ~/.ssh; cat >> ~/.ssh/authorized_keys" < "${s.identityFile ?? "id_ed25519"}.pub"`;
    },
    async verify(id): Promise<VerifyReport> {
      const s = find(id);
      if (!s) return missing(id);
      await pause(stepMs);
      const st = statuses.get(id);
      if (st && !st.reachable) return { ok: false, state: "unreachable", code: "timeout", message: "The connection timed out.", hint: "Check that the server is up and reachable from this machine." };
      forced.delete(id);
      return { ok: true, state: "connected" };
    },
    async passwordSet(id, password): Promise<VerifyReport> {
      if (!find(id)) return missing(id);
      if (platform !== "unix") return reject("unsupportedPlatform", "Remembering a password needs macOS or Linux.");
      await pause(stepMs);
      if (!accepted.has(password)) {
        forced.set(id, "needsSignIn");
        changed(id);
        return { ok: false, state: "needsSignIn", code: "auth", message: "ssh could not log in: Permission denied. One attempt was made.", hint: "Nothing is retried automatically. Check the password and try again." };
      }
      auths.set(id, "password");
      vault.add(id);
      forced.delete(id);
      changed(id);
      return { ok: true, state: "connected" };
    },
    async switchToKey(id) {
      if (!find(id)) return missing(id);
      auths.set(id, "key");
      vault.delete(id);
      forced.delete(id);
      changed(id);
    },
    onChanged(cb) {
      changedSubs.add(cb);
      return () => void changedSubs.delete(cb);
    },
    onSetup(cb) {
      setupSubs.add(cb);
      return () => void setupSubs.delete(cb);
    },
    onStatus(cb) {
      statusSubs.add(cb);
      return () => void statusSubs.delete(cb);
    },
  };
}
