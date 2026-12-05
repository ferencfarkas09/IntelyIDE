import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../ipc", async (orig) => {
  const mod = await orig<typeof import("../../ipc")>();
  const { createMockIpc } = await import("../../ipc/mock");
  return { ...mod, ipc: createMockIpc("normal", { delayScale: 0 }) };
});

import { ipc } from "../../ipc";
import { createMockServers } from "../../ipc/mock/servers";
import { createMockServersConsole, type MockConsoleHandle } from "../../ipc/mock/serversConsole";
import { railItems } from "../../platform/rail";
import { resetSettings } from "../../platform/settings";
import { installDomStubs } from "../../store/testing-u2";
import { resetServers } from "../servers/store";
import ConsolePanel from "./ConsolePanel";
import { resetConsoleStore } from "./store";

installDomStubs();
vi.setConfig({ testTimeout: 30000 });

let mock: MockConsoleHandle;
beforeEach(() => {
  resetServers();
  resetConsoleStore();
  (ipc as { servers: unknown }).servers = createMockServers({ stepMs: 0 });
  mock = createMockServersConsole({ stepMs: 0 });
  (ipc as { serversConsole: unknown }).serversConsole = mock;
});
afterEach(() => {
  cleanup();
  resetSettings();
  vi.restoreAllMocks();
});

const card = (name: string) => within(screen.getByRole("listitem", { name: new RegExp(`^${name}:`) }));

describe("the console", () => {
  it("shows a card per server with the state, the numbers and the agent files", async () => {
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server: Ready/ });
    await waitFor(() => expect(within(build).getByText("CPU")).toBeTruthy());
    expect(within(build).getByText("Ubuntu 24.04.1 LTS · x86_64")).toBeTruthy();
    expect(within(build).getByText("1.1.0")).toBeTruthy();
    // GPU box was never set up; Old box cannot be reached: each says so in words
    expect(card("GPU box").getAllByText("Needs setup").length).toBeGreaterThan(0);
    const old = await screen.findByRole("listitem", { name: /^Old box: Unreachable/ });
    expect(within(old).getByText(/stopped asking/)).toBeTruthy();
    expect(within(old).getByRole("button", { name: /Try Old box again/ })).toBeTruthy();
    // the overview table lists all three
    expect(screen.getAllByRole("row").length).toBe(4);
  });

  it("tells the backend which cards are visible and stops when they go", async () => {
    const { unmount } = render(() => <ConsolePanel />);
    await screen.findByRole("listitem", { name: /^Build server/ });
    await waitFor(() => expect(mock.calls.filter(([, k]) => k === "show").map(([id]) => id).sort()).toEqual(["build-server", "gpu-box", "old-box"]));
    unmount();
    await waitFor(() => expect(mock.calls.filter(([, k]) => k === "hide").length).toBe(3));
  });

  it("moves between the cards with the arrow keys", async () => {
    render(() => <ConsolePanel />);
    const first = await screen.findByRole("listitem", { name: /^Build server/ });
    first.focus();
    fireEvent.keyDown(first, { key: "ArrowRight" });
    await waitFor(() => expect(document.activeElement).not.toBe(first));
    expect(document.activeElement?.hasAttribute("data-card")).toBe(true);
    const last = document.activeElement as HTMLElement;
    fireEvent.keyDown(last, { key: "Home" });
    expect(document.activeElement).toBe(first);
  });

  it("an empty list says what to do", async () => {
    (ipc as { servers: unknown }).servers = createMockServers({ stepMs: 0, seed: false });
    render(() => <ConsolePanel />);
    expect(await screen.findByText("No servers yet")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add a server" })).toBeTruthy();
  });
});

describe("update", () => {
  it("shows the plan, runs it with progress and reports the new version", async () => {
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server/ });
    fireEvent.click(within(build).getByRole("button", { name: /Update the agent files on Build server/ }));
    const dlg = await screen.findByRole("dialog", { name: /Update Build server/ });
    expect(await within(dlg).findByText("Files to upload")).toBeTruthy();
    expect(within(dlg).getByText("Kept as rollback copy")).toBeTruthy();
    fireEvent.click(within(dlg).getByRole("button", { name: "Update now" }));
    expect(await within(dlg).findByText("The server runs 1.1.1.")).toBeTruthy();
    expect(within(dlg).getByText("Verify every file")).toBeTruthy();
  });

  it("a busy server cannot be updated: the button is off and the reason is shown", async () => {
    mock.setBusy("build-server", 2);
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server/ });
    fireEvent.click(within(build).getByRole("button", { name: /Update the agent files/ }));
    const dlg = await screen.findByRole("dialog", { name: /Update Build server/ });
    expect(await within(dlg).findByText(/2 run\(s\) of this IDE use the server/)).toBeTruthy();
    expect((within(dlg).getByRole("button", { name: "Update now" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("a failed step ends in an error with the server untouched", async () => {
    mock.failUpdateAt("verify");
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server/ });
    fireEvent.click(within(build).getByRole("button", { name: /Update the agent files/ }));
    const dlg = await screen.findByRole("dialog", { name: /Update Build server/ });
    fireEvent.click(await within(dlg).findByRole("button", { name: "Update now" }));
    expect(await within(dlg).findByRole("alert")).toBeTruthy();
    expect(within(dlg).getByRole("alert").textContent).toContain("verify failed");
  });
});

describe("uninstall", () => {
  const open = async () => {
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server/ });
    fireEvent.click(within(build).getByRole("button", { name: /Uninstall the IDE's files from Build server/ }));
    return screen.findByRole("alertdialog", { name: /Uninstall from Build server/ });
  };

  it("lists what exists, keeps Claude's folder unticked, and needs the typed name", async () => {
    const dlg = await open();
    expect(await within(dlg).findByText("~/.intely")).toBeTruthy();
    const claude = within(dlg).getByRole("checkbox") as HTMLInputElement;
    expect(claude.checked).toBe(false);
    const run = within(dlg).getByRole("button", { name: "Uninstall" }) as HTMLButtonElement;
    expect(run.disabled).toBe(true);
    const input = within(dlg).getByRole("textbox") as HTMLInputElement;
    fireEvent.input(input, { target: { value: "build server" } });
    expect(run.disabled).toBe(true);
    fireEvent.input(input, { target: { value: "Build server" } });
    expect(run.disabled).toBe(false);
    expect(within(dlg).getByText(/Your repositories and everything else/)).toBeTruthy();
  });

  it("a click that is not a real gesture is refused by the backend and the folders stay", async () => {
    const spy = vi.spyOn(mock, "uninstallRun");
    const dlg = await open();
    await within(dlg).findByText("~/.intely");
    fireEvent.input(within(dlg).getByRole("textbox"), { target: { value: "Build server" } });
    // a script-made click has isTrusted = false: the call says so, and the answer is a refusal
    fireEvent.click(within(dlg).getByRole("button", { name: "Uninstall" }));
    expect((await within(dlg).findByRole("alert")).textContent).toContain("only done by a click of yours");
    expect(spy).toHaveBeenCalledOnce();
    expect(spy.mock.calls[0][4]).toBe(false);
  });

  it("a real click removes and says what was removed", async () => {
    const real = mock.uninstallRun.bind(mock);
    vi.spyOn(mock, "uninstallRun").mockImplementation((id, nonce, name, claude) => real(id, nonce, name, claude, true));
    const dlg = await open();
    await within(dlg).findByText("~/.intely");
    fireEvent.input(within(dlg).getByRole("textbox"), { target: { value: "Build server" } });
    fireEvent.click(within(dlg).getByRole("button", { name: "Uninstall" }));
    expect(await within(dlg).findByText(/2 folders removed/)).toBeTruthy();
    expect(within(dlg).getByText("~/.local/share/IntelyIDE")).toBeTruthy();
  });
});

describe("the confirmation clock", () => {
  it("shows Make a new plan by itself once the confirmation has expired", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    try {
      render(() => <ConsolePanel />);
      const build = await screen.findByRole("listitem", { name: /^Build server/ });
      fireEvent.click(within(build).getByRole("button", { name: /Uninstall the IDE's files from Build server/ }));
      const dlg = await screen.findByRole("alertdialog", { name: /Uninstall from Build server/ });
      await within(dlg).findByText("~/.intely");
      fireEvent.input(within(dlg).getByRole("textbox"), { target: { value: "Build server" } });
      expect((within(dlg).getByRole("button", { name: "Uninstall" }) as HTMLButtonElement).disabled).toBe(false);
      expect(within(dlg).queryByRole("button", { name: "Make a new plan" })).toBeNull();
      // five minutes and a second later nobody touched the dialog: it says so, and the destructive button is off
      vi.advanceTimersByTime(301_000);
      expect(await within(dlg).findByRole("button", { name: "Make a new plan" })).toBeTruthy();
      expect(within(dlg).getByText(/has expired/)).toBeTruthy();
      expect((within(dlg).getByRole("button", { name: "Uninstall" }) as HTMLButtonElement).disabled).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a repository inside Claude Code's folder", () => {
  it("cannot be ticked away", async () => {
    mock.setRepoConflict("/home/me/.claude/projects/app");
    render(() => <ConsolePanel />);
    const build = await screen.findByRole("listitem", { name: /^Build server/ });
    fireEvent.click(within(build).getByRole("button", { name: /Uninstall the IDE's files from Build server/ }));
    const dlg = await screen.findByRole("alertdialog", { name: /Uninstall from Build server/ });
    await within(dlg).findByText("~/.intely");
    expect((within(dlg).getByRole("checkbox") as HTMLInputElement).disabled).toBe(true);
    expect(within(dlg).getByText(/\/home\/me\/\.claude\/projects\/app\) is inside this folder/)).toBeTruthy();
  });
});

describe("the record of changes", () => {
  it("says when it is damaged and sets it aside only after a confirmation and a real click", async () => {
    mock.setAuditDamaged(true);
    render(() => <ConsolePanel />);
    const banner = await screen.findByText(/The record of changes to servers is damaged/);
    expect(banner.closest("[role=alert]")!.textContent).toContain("paused");
    fireEvent.click(screen.getByRole("button", { name: "Set aside the damaged log" }));
    const dlg = await screen.findByRole("alertdialog", { name: /Set aside the damaged log/ });
    expect(dlg.textContent).toContain("The old file stays");
    // a script-made click is refused by the backend; the log is still damaged
    fireEvent.click(within(dlg).getByRole("button", { name: "Set it aside" }));
    expect((await within(dlg).findByRole("alert")).textContent).toContain("only set aside by a click of yours");
    expect((await mock.auditStatus()).damaged).not.toBeNull();
    const real = mock.auditReset.bind(mock);
    vi.spyOn(mock, "auditReset").mockImplementation(() => real(true));
    fireEvent.click(within(dlg).getByRole("button", { name: "Set it aside" }));
    await waitFor(() => expect(screen.queryByText(/The record of changes to servers is damaged/)).toBeNull());
    expect((await mock.auditStatus()).damaged).toBeNull();
  });

  it("shows nothing when it is intact", async () => {
    render(() => <ConsolePanel />);
    await screen.findByRole("listitem", { name: /^Build server/ });
    expect(screen.queryByText(/The record of changes to servers is damaged/)).toBeNull();
  });
});

describe("the module", () => {
  it("registers no rail item until it is switched on", async () => {
    const { register } = await import("./index");
    register();
    expect(railItems().some((i) => i.id === "servers")).toBe(false);
  });
});
