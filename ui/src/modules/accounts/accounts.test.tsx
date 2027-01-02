import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountChip, AccountDot } from "./AccountChip";
import { AccountPicker } from "./AccountPicker";
import AccountsSection from "./AccountsSection";
import { createMockAccounts, setAccountsApi, type AccountsApi } from "./api";
import { createMockIpc } from "../../ipc/mock";
import { loadWorkspace } from "../../store/workspace";
import { accountErrorText, accounts, assignAccount, loadAccounts, loadProjects, OWN_LOGIN, projectAccount, removeAccount, resetAccounts } from "./store";

const openTerminal = vi.hoisted(() => vi.fn(async (_opts: object): Promise<string | undefined> => "term-1"));
vi.mock("../terminal/store", () => ({ openTerminal }));

const WORK = "0000000000a1";
const CLIENT = "0000000000a2";

let api: AccountsApi;
beforeEach(() => {
  resetAccounts();
  openTerminal.mockClear();
  api = createMockAccounts(true);
  setAccountsApi(api);
});
afterEach(() => {
  cleanup();
  setAccountsApi(undefined);
});

describe("Settings > Claude accounts", () => {
  it("lists the computer's own login first, then each account with its state, and never an address", async () => {
    render(() => <AccountsSection />);
    await waitFor(() => expect(screen.getAllByTestId("account-state")).toHaveLength(3));
    expect(screen.getAllByTestId("account-state").map((e) => e.textContent)).toEqual(["Signed in · max", "Signed in · team", "Not signed in"]);
    expect(screen.getByTestId("accounts-list").textContent).not.toContain("@");
  });

  it("adds an account and opens the sign-in of that account in a terminal", async () => {
    render(() => <AccountsSection />);
    fireEvent.click(screen.getByTestId("account-add"));
    fireEvent.input(await screen.findByLabelText("Name"), { target: { value: " Home " } });
    fireEvent.click(screen.getByTestId("account-save"));
    await waitFor(() => expect(openTerminal).toHaveBeenCalledTimes(1));
    const made = (await api.list()).find((a) => a.name === "Home")!;
    expect(openTerminal.mock.calls[0]![0]).toEqual({ signIn: made.id, title: "Sign in: Home" });
  });

  it("says why a name is refused and keeps the form", async () => {
    render(() => <AccountsSection />);
    fireEvent.click(screen.getByTestId("account-add"));
    fireEvent.input(await screen.findByLabelText("Name"), { target: { value: "client WORK" } });
    fireEvent.click(screen.getByTestId("account-save"));
    expect((await screen.findByRole("alert")).textContent).toBe("Another account already has this name.");
    expect(openTerminal).not.toHaveBeenCalled();
  });

  it("removes only after the question, and a refused removal keeps the account", async () => {
    const remove = vi.spyOn(api, "remove").mockRejectedValueOnce({ code: "accountBusy", message: "busy" });
    render(() => <AccountsSection />);
    fireEvent.click(await screen.findByLabelText("Remove Client work"));
    expect(remove).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByTestId("account-remove-confirm"));
    expect((await screen.findByRole("alert")).textContent).toContain("still working");
    expect(screen.getAllByTestId("account-row")).toHaveLength(2);
    fireEvent.click(screen.getByTestId("account-remove-confirm"));
    await waitFor(() => expect(screen.getAllByTestId("account-row")).toHaveLength(1));
  });
});

describe("the choice in New run", () => {
  it("is not there without a second account, nor for a run that cannot have one", async () => {
    setAccountsApi(createMockAccounts(false));
    const first = render(() => <AccountPicker value={OWN_LOGIN} onChange={() => {}} offered />);
    await loadAccounts();
    expect(screen.queryByTestId("account-picker")).toBeNull();
    first.unmount();
    resetAccounts();
    setAccountsApi(api);
    render(() => <AccountPicker value={OWN_LOGIN} onChange={() => {}} offered={false} />);
    await loadAccounts();
    expect(screen.queryByTestId("account-picker")).toBeNull();
  });

  it("offers the own login and the accounts, and says when the picked one is signed out", async () => {
    const onChange = vi.fn();
    render(() => <AccountPicker value={CLIENT} onChange={onChange} offered />);
    const select = (await screen.findByLabelText("Claude account")) as HTMLSelectElement;
    expect([...select.options].map((o) => o.textContent)).toEqual(["This computer's login", "Happy Solutions", "Client work"]);
    expect((await screen.findByRole("status")).textContent).toContain("not signed in");
    fireEvent.change(select, { target: { value: WORK } });
    fireEvent.change(select, { target: { value: OWN_LOGIN } });
    expect(onChange.mock.calls).toEqual([[WORK], [OWN_LOGIN]]);
  });

  it("says when the project chose, and asks when its repositories have different accounts", async () => {
    const chosen = render(() => <AccountPicker value={WORK} fromProject onChange={() => {}} offered />);
    expect(await screen.findByText("Set for this project.")).toBeTruthy();
    chosen.unmount();
    render(() => <AccountPicker value={undefined} fromProject onChange={() => {}} offered />);
    const select = (await screen.findByLabelText("Claude account")) as HTMLSelectElement;
    expect(select.selectedOptions[0]!.textContent).toBe("Choose a Claude account");
    expect(screen.getByRole("status").textContent).toContain("different Claude accounts");
  });
});

describe("the account of a project", () => {
  it("is the repository's own, else the workspace's, else this computer's login; two different ones have to be settled", async () => {
    expect(projectAccount(["admin"])).toBeUndefined(); // not read yet: nobody may guess
    await loadAccounts();
    await loadProjects(); // the demo: the workspace has WORK, admin has CLIENT
    expect([projectAccount([]), projectAccount(["services"]), projectAccount(["admin"])]).toEqual([WORK, WORK, CLIENT]);
    expect(projectAccount(["services", "admin"])).toBeUndefined();
    await assignAccount("admin", OWN_LOGIN);
    expect(projectAccount(["admin"])).toBe(OWN_LOGIN);
    await assignAccount(undefined, undefined);
    expect(projectAccount(["services", "admin"])).toBe(OWN_LOGIN);
    await assignAccount("services", WORK);
    await removeAccount(WORK);
    expect(projectAccount(["services"])).toBe(OWN_LOGIN);
  });

  it("is set in Settings, and a refusal is said there", async () => {
    await loadWorkspace(createMockIpc("normal", { delayScale: 0 }));
    const assign = vi.spyOn(api, "assign");
    render(() => <AccountsSection />);
    const rows = await screen.findAllByTestId("account-project");
    expect(rows[0]!.textContent).toContain("The whole workspace");
    const mobile = screen.getByLabelText("Claude account of shop-mobile") as HTMLSelectElement;
    expect(mobile.selectedOptions[0]!.textContent).toBe("Same as the workspace (Happy Solutions)");
    fireEvent.change(mobile, { target: { value: CLIENT } });
    await waitFor(() => expect(projectAccount(["services"])).toBe(CLIENT));
    fireEvent.change(mobile, { target: { value: "" } });
    await waitFor(() => expect(projectAccount(["services"])).toBe(WORK));
    expect(assign.mock.calls).toEqual([["services", CLIENT], ["services", undefined]]);
    assign.mockRejectedValueOnce({ code: "accountsFile", message: "raw" });
    fireEvent.change(mobile, { target: { value: CLIENT } });
    expect((await screen.findByRole("alert")).textContent).toContain("cannot be read or saved");
  });

  it("is not offered while there is no second account", async () => {
    await loadWorkspace(createMockIpc("normal", { delayScale: 0 }));
    setAccountsApi(createMockAccounts(false));
    render(() => <AccountsSection />);
    await loadAccounts();
    await loadProjects();
    expect(accounts()).toHaveLength(0);
    expect(screen.queryByTestId("account-project")).toBeNull();
  });
});

describe("the badge of a run", () => {
  it("shows the name, and says so when the account is gone", async () => {
    render(() => <><AccountChip id={WORK} /><AccountChip id="0000000000ff" /></>);
    await loadAccounts();
    expect(screen.getAllByTestId("account-chip").map((e) => e.textContent)).toEqual(["Happy Solutions", "Removed account"]);
  });

  it("is a named dot in the narrow run list", async () => {
    render(() => <AccountDot id={CLIENT} />);
    await loadAccounts();
    expect(screen.getByRole("img", { name: "Claude account: Client work" }).dataset.color).toBe("amber");
  });

  it("puts a refusal in the person's words, and leaves an unknown one as it came", () => {
    expect(accountErrorText({ code: "accountUnknown", message: "raw" })).toContain("was removed");
    expect(accountErrorText({ code: "other", message: "raw" })).toBe("raw");
  });
});
