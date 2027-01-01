import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ipc } from "../../ipc";
import { capsOfProvider } from "../../ipc/providerCaps";
import { RunHeader } from "../../components/chat/RunHeader";
import { stopDoneWording, stopWhat, isAskableKind } from "../../components/chat/Cards";
import { emptyView, reduceEvents } from "../../store/agent-reducer";
import { installDomStubs } from "../../store/testing-u2";
import type { AgentRow } from "../../store/agents";
import { startRequest } from "../runs/newRunLogic";
import { chromeRemembered, ComputerSwitches, computerRequest, rememberChrome } from "./RunSwitches";
import ComputerSection from "./ComputerSection";
import { computerEnabled, normalizeHost, setComputerEnabled } from "./toggle";

installDomStubs();
afterEach(() => {
  vi.restoreAllMocks();
  cleanup();
  setComputerEnabled(false);
});

const row = (over: Partial<AgentRow>): AgentRow => ({ agentId: "a1", provider: "claude", role: "reviewer", model: "claude-sonnet-5-5", title: "t", status: "running", permission: "ask", requested: { permission: "ask" }, repoIds: ["admin"], caps: capsOfProvider("claude"), enforcement: "bestEffort", startedAt: 0, needs: 0, ...over });

describe("the extras toggle", () => {
  it("is off by default and nothing is offered while it is off", () => {
    expect(computerEnabled()).toBe(false);
    render(() => <ComputerSwitches value={{}} onChange={() => {}} offered={true} bypass={false} />);
    expect(screen.queryByTestId("computer-switches")).toBeNull();
  });

  it("shows the two switches when on, only for a run that can have them, and warns in Bypass", () => {
    setComputerEnabled(true);
    const picks: unknown[] = [];
    const { unmount } = render(() => <ComputerSwitches value={{}} onChange={(n) => picks.push(n)} offered={false} bypass={false} />);
    expect(screen.queryByTestId("computer-switches")).toBeNull();
    unmount();
    render(() => <ComputerSwitches value={{ chrome: true }} onChange={(n) => picks.push(n)} offered={true} bypass={true} />);
    expect(screen.getByTestId("computer-switches")).toBeTruthy();
    expect(screen.getByTestId("computer-bypass-warning").textContent).toMatch(/Bypass/);
  });

  it("the request carries only what was switched on, never for an Auto run or a run on a server", () => {
    expect(computerRequest({})).toEqual({});
    expect(computerRequest({ chrome: true })).toEqual({ computer: { chrome: true, terminal: false } });
    const draft = { role: "r", repoIds: ["a"], prompt: "p", mode: "role" as const, computer: { chrome: true, terminal: true } };
    expect(startRequest(draft, { provider: "claude" }, "claude")).toMatchObject({ computer: { chrome: true, terminal: true } });
    expect(startRequest({ ...draft, mode: "auto" }, { provider: "claude" }, "claude")).not.toHaveProperty("computer");
    expect(startRequest(draft, { provider: "claude" }, "claude", "server-1")).not.toHaveProperty("computer");
    expect(startRequest(draft, { provider: "codex" }, "codex")).not.toHaveProperty("computer");
    expect(startRequest({ ...draft, computer: {} }, { provider: "claude" }, "claude")).not.toHaveProperty("computer");
  });
});

describe("Settings > Computer use", () => {
  it("normalises hosts the person adds, and refuses what is not one", () => {
    expect(normalizeHost(" https://Corp.Example.com/path?q=1 ")).toBe("corp.example.com");
    expect(normalizeHost("*.example.org")).toBe("example.org");
    expect(normalizeHost("localhost")).toBeUndefined();
    expect(normalizeHost("not a host")).toBeUndefined();
    expect(normalizeHost("")).toBeUndefined();
  });

  it("explains the screen gap and keeps the list out of sight while the extra is off", () => {
    render(() => <ComputerSection />);
    expect(screen.getByText(/Computer use does not work in the non-interactive mode/)).toBeTruthy();
    expect(screen.queryByTestId("computer-hosts")).toBeNull();
    expect(screen.getByTestId("computer-privacy").textContent).toMatch(/model provider/);
  });

  it("adds and removes a host of the person's own list", async () => {
    vi.spyOn(ipc.settings, "set").mockResolvedValue(undefined as never);
    setComputerEnabled(true);
    render(() => <ComputerSection />);
    fireEvent.input(screen.getByTestId("computer-host-input"), { target: { value: "corp.example.com" } });
    fireEvent.click(screen.getByTestId("computer-host-add"));
    await waitFor(() => expect(screen.getByTestId("computer-hosts").textContent).toContain("corp.example.com"));
    fireEvent.click(screen.getByRole("button", { name: "Remove corp.example.com" }));
    await waitFor(() => expect(screen.getByTestId("computer-hosts").textContent).not.toContain("corp.example.com"));
  });
});

describe("the run header chip", () => {
  it("shows nothing until the host says a surface is on, then each part turns off and the stop turns both off", async () => {
    const off = vi.spyOn(ipc, "agentComputerSet").mockResolvedValue({ chrome: false, terminal: true, epoch: 2 });
    const stop = vi.spyOn(ipc, "agentComputerRevoke").mockResolvedValue({ chrome: false, terminal: false, epoch: 3 });
    const { unmount } = render(() => <RunHeader agent={row({})} stopping={false} onInterrupt={() => {}} onRewind={() => {}} />);
    expect(screen.queryByTestId("computer-chip")).toBeNull();
    unmount();
    render(() => <RunHeader agent={row({ computer: { chrome: true, terminal: true, epoch: 1 } })} stopping={false} onInterrupt={() => {}} onRewind={() => {}} />);
    expect(screen.getByTestId("computer-chip").textContent).toContain("Chrome · Terminal");
    fireEvent.click(screen.getByTestId("computer-off-chrome"));
    await waitFor(() => expect(off).toHaveBeenCalledWith("a1", "chrome", false));
    fireEvent.click(screen.getByTestId("computer-revoke"));
    await waitFor(() => expect(stop).toHaveBeenCalledWith("a1"));
  });
});

describe("turning a surface on from the run header", () => {
  const header = (over: Partial<AgentRow>) => render(() => <RunHeader agent={row(over)} stopping={false} onInterrupt={() => {}} onRewind={() => {}} />);

  it("is offered only while the extra is on, for a local Claude run, and only for what is off", async () => {
    const set = vi.spyOn(ipc, "agentComputerSet").mockResolvedValue({ chrome: true, terminal: false, epoch: 2 });
    const off = header({});
    expect(screen.queryByTestId("computer-on-chrome")).toBeNull();
    off.unmount();
    setComputerEnabled(true);
    for (const over of [{ location: "server-1" }, { provider: "codex" }] as Partial<AgentRow>[]) {
      const other = header(over);
      expect(screen.queryByTestId("computer-on-chrome")).toBeNull();
      other.unmount();
    }
    const on = header({ computer: { chrome: true, terminal: false, epoch: 1 } });
    expect(screen.queryByTestId("computer-on-chrome")).toBeNull();
    expect(screen.getByTestId("computer-on-terminal")).toBeTruthy();
    on.unmount();
    header({});
    expect(set).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("computer-on-chrome"));
    await waitFor(() => expect(set).toHaveBeenCalledWith("a1", "chrome", true));
  });
});

describe("Chrome of the last start", () => {
  it("is on only when every chosen repository had it, and a start changes only its own repositories", () => {
    expect(chromeRemembered(["a", "b"], ["a"])).toBe(true);
    expect(chromeRemembered(["a", "b"], ["a", "c"])).toBe(false);
    expect(chromeRemembered(["a"], [])).toBe(false);
    for (const junk of [undefined, null, "a", { a: true }]) expect(chromeRemembered(junk, ["a"])).toBe(false);
    expect(rememberChrome(["a", "b"], ["b", "c"], true)).toEqual(["a", "b", "c"]);
    expect(rememberChrome(["a", "b", 3], ["b"], false)).toEqual(["a"]);
    expect(rememberChrome(undefined, ["a"], true)).toEqual(["a"]);
  });
});

describe("the reducer", () => {
  const base = { agentId: "a1", provider: "claude", ts: 1 };
  it("keeps what the host says and forgets it with a new session", () => {
    const reduce = (view: ReturnType<typeof emptyView>, e: never) => reduceEvents(view, [e]);
    let v = emptyView("a1");
    v = reduce(v, { ...base, seq: 1, kind: "permission.grants", acceptAll: false, computer: { chrome: true, terminal: false, epoch: 4 } } as never);
    expect(v.computer).toEqual({ chrome: true, terminal: false, epoch: 4 });
    v = reduce(v, { ...base, seq: 2, kind: "permission.grants", acceptAll: false, computer: { chrome: false, terminal: false, epoch: 5 } } as never);
    expect(v.computer).toBeUndefined();
    v = reduce(v, { ...base, seq: 3, kind: "permission.grants", acceptAll: false, computer: { chrome: true, terminal: true, epoch: 6 } } as never);
    v = reduce(v, { ...base, seq: 4, kind: "session.started", model: "m", effective: { permission: "ask" } } as never);
    expect(v.computer).toBeUndefined();
  });
});

describe("the card", () => {
  const offer = { kind: "computer", rule: "chrome.origin", scope: "chrome.origin: https://example.com", repo: "/r", like: { kind: "computer", head: ["chrome", "origin", "https://example.com"] } } as never;
  it("is an askable kind, says what it is about, and names what the person allowed", () => {
    expect(isAskableKind("computer")).toBe(true);
    expect(stopWhat(offer)).toBe("https://example.com");
    expect(stopDoneWording({ confirm: offer, outcome: "allow", grant: "once" })).toBe("You allowed this once: https://example.com");
    expect(stopDoneWording({ confirm: offer, outcome: "allow", grant: "like" })).toBe("You allowed this for this run: https://example.com");
  });
});
