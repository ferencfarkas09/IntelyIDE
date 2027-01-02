// The Claude accounts of this computer, one shared list for Settings, New run and the badges. The login `claude` already has is no
// entry of the list: a run without an account works with it, exactly as before there were accounts.
import { createSignal } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import { toast } from "../../ui-kit";
import { accountsApi, type AccountStatus, type ClaudeAccount, type ProjectAccounts } from "./api";

export const ACCOUNT_COLORS = ["violet", "blue", "green", "amber", "rose", "teal"] as const;

/** What a request says to mean the login of this computer; a request that says nothing means the account of the project. */
export const OWN_LOGIN = "own";
/** The key of the computer's own login in the map of states. */
const OWN = "";

const [accounts, setAccounts] = createSignal<ClaudeAccount[]>([]);
const [loaded, setLoaded] = createSignal(false);
const [loadError, setLoadError] = createSignal<unknown>();
/** `null` = asked, and the CLI could not say. */
const [states, setStates] = createSignal<Record<string, AccountStatus | null>>({});

/** Undefined while it is not known. */
const [projects, setProjects] = createSignal<ProjectAccounts | undefined>();

export { accounts, loaded, loadError, projects };

const ERRORS = ["accountName", "accountNameTaken", "accountLimit", "accountUnknown", "accountBusy", "accountLogout", "accountAsk", "accountsFile", "accountProvider", "accountRemote", "accountFork", "accountConflict", "claudeNotFound"] as const;

/** A refusal in the person's own language; anything this page does not know keeps the message it came with. */
export function accountErrorText(e: unknown): string {
  const err = e as { code?: string; message?: string } | null;
  const known = ERRORS.find((c) => c === err?.code);
  return known ? t(`accounts.err.${known}`) : (err?.message ?? String(e));
}

let inflight: Promise<void> | undefined;
export function loadAccounts(): Promise<void> {
  inflight ??= accountsApi()
    .list()
    .then(
      (all) => (setAccounts(all), setLoadError(undefined)),
      (e) => void setLoadError(e),
    )
    .finally(() => {
      setLoaded(true);
      inflight = undefined;
    });
  return inflight;
}

/** The list is read once, by whoever needs it first. */
export function ensureAccounts(): void {
  if (!loaded()) void loadAccounts();
}

/** Read each time it is shown: a repository that was just added can have an account from another workspace. */
export async function loadProjects(): Promise<void> {
  setProjects(await accountsApi().projects().catch(() => undefined));
}

/** Without a repository: the open workspace. Without an account: none of its own. */
export async function assignAccount(repoId: string | undefined, account: string | undefined): Promise<void> {
  setProjects(await accountsApi().assign(repoId, account));
}

/**
 * The account a run on these repositories starts with when nobody picks one: an id or `OWN_LOGIN`. Undefined = it has to be picked, because
 * the repositories have different ones (or it is not known what they have). The same rule as `AccountStore::for_repos` of the host.
 */
export function projectAccount(repoIds: readonly string[]): string | undefined {
  const p = projects();
  if (!p) return undefined;
  const whole = p.workspace ?? OWN_LOGIN;
  const asked = new Set(repoIds.length ? repoIds.map((id) => p.repos[id] ?? whole) : [whole]);
  return asked.size === 1 ? [...asked][0] : undefined;
}

export const accountOf = (id: string | undefined): ClaudeAccount | undefined => (id ? accounts().find((a) => a.id === id) : undefined);
/** The name to show for the account of a run; one that is no longer in the list says so. */
export const accountName = (id: string): string => accountOf(id)?.name ?? t("accounts.removedAccount");

/** What is known about a login: undefined while nobody asked, null when the CLI could not say. */
export const accountState = (id?: string): AccountStatus | null | undefined => states()[id ?? OWN];

/** Asks the CLI (it starts for a moment). Never rejects. */
export async function refreshStatus(id?: string): Promise<AccountStatus | null> {
  const s = await accountsApi().status(id).catch(() => null);
  setStates((all) => ({ ...all, [id ?? OWN]: s }));
  return s;
}

export async function createAccount(name: string, color?: string): Promise<ClaudeAccount> {
  const a = await accountsApi().create(name, color);
  setAccounts((all) => [...all, a]);
  setStates((all) => ({ ...all, [a.id]: { loggedIn: false } }));
  return a;
}

export async function updateAccount(id: string, name: string, color?: string): Promise<void> {
  const next = await accountsApi().update(id, name, color);
  setAccounts((all) => all.map((a) => (a.id === id ? next : a)));
}

export async function removeAccount(id: string): Promise<void> {
  await accountsApi().remove(id);
  setAccounts((all) => all.filter((a) => a.id !== id));
  await loadProjects();
}

/**
 * Opens a terminal tab with the sign-in of the claude CLI itself. The person types there and on the provider's own page; when the
 * program ends the CLI is asked whether it worked. Resolves false when the terminal could not open.
 */
export async function signIn(id: string): Promise<boolean> {
  const { openTerminal } = await import("../terminal/store");
  const name = accountName(id);
  const term = await openTerminal({ signIn: id, title: t("accounts.signIn.tab", { name }) });
  if (!term) return false;
  const off = ipc.term.onExit((e) => {
    if (e.termId !== term) return;
    off();
    void refreshStatus(id).then((s) => (s?.loggedIn ? toast.success(t("accounts.signIn.done", { name })) : toast.error(t("accounts.signIn.failed", { name }))));
  });
  return true;
}

/** Test helper. */
export function resetAccounts(): void {
  setAccounts([]);
  setStates({});
  setProjects(undefined);
  setLoaded(false);
  setLoadError(undefined);
  inflight = undefined;
}
