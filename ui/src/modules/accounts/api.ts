// Backend of Settings > Claude accounts: the `accounts_*` commands in the app, a small in-memory list in the browser demo
// (`?accounts=demo` starts it with two accounts).
import { call } from "../../ipc/rpc";
import { inTauri } from "../l10n/api";

export interface ClaudeAccount {
  id: string;
  /** What the person calls it ("Work"). */
  name: string;
  color?: string;
  createdAt: number;
}

/** What the claude CLI says about a login. No address and no organisation: the app does not take them over. */
export interface AccountStatus {
  loggedIn: boolean;
  /** The plan in the CLI's own word ("max"). */
  plan?: string;
}

/** The accounts the open workspace and its repositories were given: an account id, or `own` for the login of this computer. */
export interface ProjectAccounts {
  workspace?: string | null;
  /** By repository id; one that is not here follows the workspace. */
  repos: Record<string, string>;
}

export interface AccountsApi {
  list(): Promise<ClaudeAccount[]>;
  create(name: string, color?: string): Promise<ClaudeAccount>;
  update(id: string, name: string, color?: string): Promise<ClaudeAccount>;
  /** Without an id: the login `claude` has on this computer. */
  status(id?: string): Promise<AccountStatus>;
  /** Signs the account out, then deletes its folder. */
  remove(id: string): Promise<void>;
  projects(): Promise<ProjectAccounts>;
  /** Without a repository: the open workspace. Without an account: none of its own. */
  assign(repoId: string | undefined, account: string | undefined): Promise<ProjectAccounts>;
}

const tauriApi: AccountsApi = {
  list: () => call("accounts_list", {}),
  create: (name, color) => call("accounts_create", { name, color }),
  update: (id, name, color) => call("accounts_update", { id, name, color }),
  status: (id) => call("accounts_status", { id }),
  remove: (id) => call("accounts_remove", { id }),
  projects: () => call("accounts_projects", {}),
  assign: (repoId, account) => call("accounts_assign", { repoId, account }),
};

export function createMockAccounts(demo: boolean): AccountsApi {
  let all: ClaudeAccount[] = demo
    ? [
        { id: "0000000000a1", name: "Happy Solutions", color: "blue", createdAt: 1 },
        { id: "0000000000a2", name: "Client work", color: "amber", createdAt: 2 },
      ]
    : [];
  let given: ProjectAccounts = demo ? { workspace: "0000000000a1", repos: { admin: "0000000000a2" } } : { repos: {} };
  const find = (id: string): ClaudeAccount => {
    const a = all.find((x) => x.id === id);
    if (!a) throw { code: "accountUnknown", message: "unknown account" };
    return a;
  };
  let n = 0;
  return {
    list: async () => all.map((a) => ({ ...a })),
    create: async (name, color) => {
      if (all.some((a) => a.name.toLowerCase() === name.trim().toLowerCase())) throw { code: "accountNameTaken", message: "taken" };
      const a: ClaudeAccount = { id: `0000000000b${n++}`, name: name.trim(), ...(color ? { color } : {}), createdAt: Date.now() };
      all = [...all, a];
      return { ...a };
    },
    update: async (id, name, color) => Object.assign(find(id), { name: name.trim(), color }),
    status: async (id) => (!id ? { loggedIn: true, plan: "max" } : find(id).id === "0000000000a1" ? { loggedIn: true, plan: "team" } : { loggedIn: false }),
    remove: async (id) => {
      find(id);
      all = all.filter((a) => a.id !== id);
      given = { ...(given.workspace === id ? {} : { workspace: given.workspace }), repos: Object.fromEntries(Object.entries(given.repos).filter(([, a]) => a !== id)) };
    },
    projects: async () => structuredClone(given),
    assign: async (repoId, account) => {
      const { [repoId ?? ""]: _old, ...rest } = given.repos;
      given = repoId ? { ...given, repos: account ? { ...rest, [repoId]: account } : rest } : { ...given, workspace: account === "own" ? undefined : account };
      return structuredClone(given);
    },
  };
}

let override: AccountsApi | undefined;
export const setAccountsApi = (api: AccountsApi | undefined): void => void (override = api);

let mock: AccountsApi | undefined;
export function accountsApi(): AccountsApi {
  if (override) return override;
  if (inTauri()) return tauriApi;
  return (mock ??= createMockAccounts(/[?&]accounts=demo\b/.test(globalThis.location?.search ?? "")));
}
