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

export interface AccountsApi {
  list(): Promise<ClaudeAccount[]>;
  create(name: string, color?: string): Promise<ClaudeAccount>;
  update(id: string, name: string, color?: string): Promise<ClaudeAccount>;
  /** Without an id: the login `claude` has on this computer. */
  status(id?: string): Promise<AccountStatus>;
  /** Signs the account out, then deletes its folder. */
  remove(id: string): Promise<void>;
}

const tauriApi: AccountsApi = {
  list: () => call("accounts_list", {}),
  create: (name, color) => call("accounts_create", { name, color }),
  update: (id, name, color) => call("accounts_update", { id, name, color }),
  status: (id) => call("accounts_status", { id }),
  remove: (id) => call("accounts_remove", { id }),
};

export function createMockAccounts(demo: boolean): AccountsApi {
  let all: ClaudeAccount[] = demo
    ? [
        { id: "0000000000a1", name: "Happy Solutions", color: "blue", createdAt: 1 },
        { id: "0000000000a2", name: "Client work", color: "amber", createdAt: 2 },
      ]
    : [];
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
