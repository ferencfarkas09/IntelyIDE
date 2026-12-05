import type { Change, ChangeKind, FileContents } from "../bindings";
import type { Unsubscribe } from "./index";
import { call, subscribe } from "./rpc";

/** How the IDE signs in to a server: your own key or agent (default), or a password remembered in the OS vault (less safe, Unix only). */
export type AuthMode = "key" | "password";

/** What the server card shows as its state; each one except `connected` has a recovery action. */
export type ServerState = "unknown" | "connected" | "needsSignIn" | "hostKeyChanged" | "unreachable";

/** A server the IDE can run agents on over SSH. The keys come from the user's ~/.ssh/config and agent; a password is never in the settings (only, if you ask for it, in the OS vault). */
export interface ServerCfg {
  id: string;
  name: string;
  /** A host from ~/.ssh/config, or user@host. */
  destination: string;
  port?: number;
  /** Folder on the server that holds the repositories, e.g. `~/work`. */
  root: string;
  maxAgents: number;
  enabled: boolean;
  /** Where a repository lives on this server when it is not `<root>/<folder name>`: repository key to an absolute or `~/` path. */
  repoPaths?: Record<string, string>;
  /** Default `key`. */
  auth?: AuthMode;
  /** Absolute path of the private key file used with `-i` (a generated key lives in the IDE's state folder); absent = ssh's own choice (config, agent). */
  identityFile?: string;
  /** Reserved for later milestones (limit of background jobs); 1..64. */
  maxJobs?: number;
  /** Seconds between background health checks; absent = off. 30..3600. */
  healthPoll?: number;
  /** Reserved for later milestones. */
  sandbox?: boolean;
}

export interface ServerStatusError {
  code: string;
  message: string;
  hint?: string;
}

export interface ServerStatus {
  reachable: boolean;
  os?: string;
  arch?: string;
  home?: string;
  node: { version?: string; path?: string; ok: boolean };
  /** `loggedIn` is null when the check could not tell. */
  claude: { path?: string; version?: string; loggedIn?: boolean | null };
  git: { path?: string; version?: string };
  bundle: { version?: string; ok: boolean };
  sdk: { ok: boolean; version?: string; detail?: string };
  ready: boolean;
  checkedAt: string;
  error?: ServerStatusError;
}

/** A problem with the IDE's own setup that the card must show (never silent). */
export type ServerWarning = "knownHostsFallback" | "signInFlagsNotSaved";

export interface ServerView {
  cfg: ServerCfg;
  /** The state the card shows. */
  state: ServerState;
  /** `true` when a password for this server is saved in the OS vault. */
  passwordStored: boolean;
  /** The host key saved in the IDE's own known_hosts for this server, when there is one. */
  hostKey?: { keyType: string; fingerprint: string } | null;
  warnings: ServerWarning[];
  /** Absent until the first check. */
  status?: ServerStatus;
  /** Live runs on it now. */
  running: number;
}

export type SetupStepName = "probe" | "prepare" | "node" | "bundle" | "sdk" | "claude" | "verify";

export interface SetupEvent {
  id: string;
  step: SetupStepName;
  state: "started" | "done" | "skipped" | "failed" | "info";
  message: string;
}

export interface SetupOptions {
  installNode: boolean;
  installBundle: boolean;
  installSdk: boolean;
  installClaude: boolean;
}

export interface RepoState {
  name: string;
  /** Where it is looked for on the server (`~/...` or absolute); empty when the folder name cannot be used there. */
  path: string;
  /** The path comes from the server's mapping, not from `<root>/<folder name>`. */
  mapped?: boolean;
  exists: boolean;
  isGit: boolean;
  branch?: string;
  dirty?: boolean;
  origin?: string;
}

/** A workspace repository on a server: its state there and the key its folder is saved under. */
export interface RepoRow extends RepoState {
  repoId: string;
  key: string;
  /** `<root>/<folder name>`; absent when the folder name cannot be used there. */
  defaultPath?: string;
}

/** What a search of the server found for one workspace repository (nothing is saved by a search). */
export interface FoundRow {
  repoId: string;
  key: string;
  candidates: { path: string; origin?: string }[];
}

/** The read-only view of a repository's working copy on a server (`servers_changes`). */
export interface ServerChanges {
  /** `server(<name>)`: where these changes are. */
  source: string;
  /** `ok`, or why there is nothing to list: the folder is missing, it is no git repository, or git failed (`error`). */
  state: "ok" | "missing" | "notGit" | "error";
  /** The real folder on the server (links followed). */
  physical?: string | null;
  head?: string | null;
  branch?: string | null;
  detached: boolean;
  ahead: number;
  behind: number;
  origin?: string | null;
  changes: Change[];
  /** All changed files; more than `changes.length` when the list was cut at 500. */
  total: number;
  truncated: boolean;
  error?: string | null;
  updatedAtMs: number;
}

export type TransferDirection = "bring" | "send";

export interface TransferBlocked {
  path: string;
  code: string;
  reason: string;
}

/** What the confirmation dialog of a patch transfer shows; computing it changes nothing. */
export interface TransferPlan {
  direction: TransferDirection;
  files: { path: string; origPath?: string | null; kind: ChangeKind; untracked: boolean }[];
  tracked: number;
  untracked: number;
  serverHead?: string | null;
  localHead?: string | null;
  sameOrigin: boolean;
  sameHead: boolean;
  /** The destination has no uncommitted change; otherwise the person may choose "apply on top". */
  destinationClean: boolean;
  blocked: TransferBlocked[];
  /** Paths that run or configure something on their own, or become executable: they travel only with the extra tick. */
  risky: { path: string; code: string }[];
  /** Lines added and removed per file, as git reads the patch (`null` for a binary file). */
  stat: { path: string; added?: number | null; deleted?: number | null; binary: boolean }[];
  /** Size of the patch in bytes. */
  bytes: number;
  /** Identifies exactly this patch; the apply goes ahead only when it builds the same one. */
  patchId: string;
  /** Why nothing can happen at all, and what to do about it. */
  refusal?: { code: string; message: string } | null;
}

export interface TransferApplied {
  files: number;
  bytes: number;
}

export type ServerDraft = Omit<ServerCfg, "id"> & { id?: string };

/** What this system can do for the wizard. Passwords and key install through ssh need Unix. */
export interface ServersCapabilities {
  platform: "unix" | "windows";
  /** Remember a password in the OS vault, and the one-time password key install (askpass through a FIFO). */
  passwords: boolean;
  /** Generate an ed25519 key with ssh-keygen. */
  keygen: boolean;
}

export interface HostKeyEntry {
  keyType: string;
  /** `SHA256:...` as `ssh-keygen -l` prints it. */
  fingerprint: string;
  /** The OpenSSH randomart picture (multi-line text), when ssh-keygen could draw it. */
  randomart?: string;
}

/** What the server offers and what is saved. `changed` has no way to trust from the UI: the saved key has to be forgotten first, by typing the host. */
export interface HostKeyReport {
  host: string;
  port: number;
  status: "unknown" | "known" | "changed";
  offered: HostKeyEntry[];
  /** `source`: `app` is the IDE's own file (can be forgotten here); `user` is ~/.ssh/known_hosts and `system` /etc/ssh/ssh_known_hosts (removed by the person with `ssh-keygen -R`). */
  saved: { keyType: string; fingerprint: string; source?: "app" | "user" | "system" }[];
}

export interface DetectedKey {
  /** Absolute path of the private key file. */
  path: string;
  /** File name, e.g. `id_ed25519`. */
  name: string;
  keyType?: string;
  /** `SHA256:...` of the public half, when a `.pub` file is next to it. */
  fingerprint?: string;
}

export interface DetectedKeys {
  keys: DetectedKey[];
  /** `SSH_AUTH_SOCK` is set (an agent may hold keys). */
  agent: boolean;
}

export interface GeneratedKey {
  /** Private key path (mode 0600). */
  path: string;
  publicKey: string;
  fingerprint: string;
  location: "state" | "ssh";
}

export interface VerifyReport {
  ok: boolean;
  state: ServerState;
  /** Already masked and safe to show. */
  message?: string;
  hint?: string;
  code?: string;
}

/** Remote servers: connection settings, checks, one-click setup, repositories on the server. */
export interface ServersIpc {
  list(): Promise<ServerView[]>;
  /** An empty or missing id creates a server (the backend makes the id from the name). Rejects with `{ code, message }`. */
  save(cfg: ServerDraft): Promise<ServerCfg>;
  /** Refused while runs are live on the server. */
  remove(id: string): Promise<void>;
  probe(id: string): Promise<ServerStatus>;
  /** Progress arrives through `onSetup`; this resolves when the setup ended (a "failed" event carries the reason) and `onStatus` fires at the end. */
  setup(id: string, options: SetupOptions): Promise<void>;
  /** One state per workspace repository id, in the order given. */
  repos(id: string, repoIds: string[]): Promise<RepoRow[]>;
  /** One bounded read-only search of the server for git repositories, matched to the workspace repositories by origin. */
  findRepos(id: string, repoIds: string[]): Promise<FoundRow[]>;
  /** Saves the folder of one repository on the server (`null` = back to the default) and returns the server's entry. */
  setRepoPath(id: string, key: string, path: string | null): Promise<ServerCfg>;
  /** Clones the repository's origin on the server, with the server's own git credentials. */
  clone(id: string, repoId: string): Promise<void>;
  /** One read-only `git status` of the repository's folder on the server. Rejects with `{ code: "ssh" | ..., message }` when the server cannot be reached. */
  changes(id: string, repoId: string): Promise<ServerChanges>;
  /** Both sides of one changed file on the server, for the diff viewer. */
  file(id: string, repoId: string, file: string, origPath: string | undefined, untracked: boolean, reveal: boolean): Promise<FileContents>;
  /** Computes what a transfer would do. Changes nothing. */
  transferPlan(id: string, repoId: string, direction: TransferDirection): Promise<TransferPlan>;
  /** "Bring changes here": the server's uncommitted changes become uncommitted changes of the local working tree. Only after the person confirmed. */
  transferBring(id: string, repoId: string, onTop: boolean, planId: string, acceptRisky: boolean): Promise<TransferApplied>;
  /** "Send my changes there". Only after the person confirmed. */
  transferSend(id: string, repoId: string, onTop: boolean, planId: string, acceptRisky: boolean): Promise<TransferApplied>;
  /** The command line for a terminal, e.g. `ssh -p 2222 dev@build1`. */
  sshCommand(id: string): Promise<string>;
  /** Pure: what this system can do. */
  capabilities(): Promise<ServersCapabilities>;
  /** Pure (no ssh, no process): the private keys in ~/.ssh and whether an agent is set. */
  detectKeys(): Promise<DetectedKeys>;
  /** Wizard step 2: asks the server for its host key (ssh-keyscan; no credentials are sent) and compares it with what is saved. Changes nothing. */
  hostKeyScan(host: string, port: number): Promise<HostKeyReport>;
  /** Saves the key with exactly this fingerprint, only on the explicit Trust click; refused for a changed key (`hostKeyChanged`). */
  hostKeyTrust(host: string, port: number, fingerprint: string): Promise<void>;
  /** Removes the saved key of this host from the IDE's known_hosts. `typed` must equal `host`. Returns the fingerprints removed. */
  hostKeyForget(host: string, port: number, typed: string): Promise<string[]>;
  /** Generates an ed25519 key (no passphrase) for the server `id`: in the IDE's state folder by default, in ~/.ssh only when asked. Sets the entry's `identityFile`. Does not install it. */
  keygen(id: string, inSshDir: boolean): Promise<GeneratedKey>;
  /**
   * Installs the public key of the entry's identity file in `~/.ssh/authorized_keys` on the server. `password` is the ONE-TIME password: it goes to ssh through a
   * FIFO, one attempt, never retried, never stored. Unix only; elsewhere use `installCommand`.
   */
  keyInstall(id: string, password: string): Promise<void>;
  /** The command for the person's own terminal that installs the public key (Windows, or when the password route is not wanted). */
  installCommand(id: string): Promise<string>;
  /** Signs in with the key or agent (BatchMode, one connection) and reports the card state. Never prompts. */
  verify(id: string): Promise<VerifyReport>;
  /** One login attempt with the password; on success it is saved in the OS vault under `servers/<id>/password` and the entry becomes `auth: "password"`. Clears "Needs sign-in". Unix only. */
  passwordSet(id: string, password: string): Promise<VerifyReport>;
  /** "Switch to key": deletes the saved password, sets `auth: "key"`, clears "Needs sign-in". */
  switchToKey(id: string): Promise<void>;
  /** Fires when something about a server changed that the list shows (state, host key, auth). Reload the list. */
  onChanged(cb: (id: string) => void): Unsubscribe;
  onSetup(cb: (e: SetupEvent) => void): Unsubscribe;
  onStatus(cb: (id: string, status: ServerStatus) => void): Unsubscribe;
}

export function createTauriServers(): ServersIpc {
  return {
    list: () => call("servers_list"),
    save: (cfg) => call("servers_save", { cfg }),
    remove: (id) => call("servers_remove", { id }),
    probe: (id) => call("servers_probe", { id }),
    setup: (id, options) => call("servers_setup", { id, options }),
    repos: (id, repoIds) => call("servers_repos", { id, repoIds }),
    findRepos: (id, repoIds) => call("servers_find_repos", { id, repoIds }),
    setRepoPath: (id, key, path) => call("servers_set_repo_path", { id, key, path }),
    clone: (id, repoId) => call("servers_clone", { id, repoId }),
    changes: (id, repoId) => call("servers_changes", { id, repoId }),
    file: (id, repoId, file, origPath, untracked, reveal) => call("servers_file", { id, repoId, file, origPath: origPath ?? null, untracked, reveal }),
    transferPlan: (id, repoId, direction) => call("servers_transfer_plan", { id, repoId, direction }),
    transferBring: (id, repoId, onTop, planId, acceptRisky) => call("servers_transfer_bring", { id, repoId, onTop, planId, acceptRisky }),
    transferSend: (id, repoId, onTop, planId, acceptRisky) => call("servers_transfer_send", { id, repoId, onTop, planId, acceptRisky }),
    sshCommand: (id) => call("servers_ssh_command", { id }),
    capabilities: () => call("servers_capabilities"),
    detectKeys: () => call("servers_detect_keys"),
    hostKeyScan: (host, port) => call("servers_hostkey_scan", { host, port }),
    hostKeyTrust: (host, port, fingerprint) => call("servers_hostkey_trust", { host, port, fingerprint }),
    hostKeyForget: (host, port, typed) => call("servers_hostkey_forget", { host, port, typed }),
    keygen: (id, inSshDir) => call("servers_keygen", { id, inSshDir }),
    keyInstall: (id, password) => call("servers_key_install", { id, password }),
    installCommand: (id) => call("servers_install_command", { id }),
    verify: (id) => call("servers_verify", { id }),
    passwordSet: (id, password) => call("servers_password_set", { id, password }),
    switchToKey: (id) => call("servers_switch_to_key", { id }),
    onChanged: (cb) => subscribe<{ id: string }>("servers:changed", (p) => cb(p.id)),
    onSetup: (cb) => subscribe<SetupEvent>("servers:setup", cb),
    onStatus: (cb) => subscribe<{ id: string; status: ServerStatus }>("servers:status", (p) => cb(p.id, p.status)),
  };
}
