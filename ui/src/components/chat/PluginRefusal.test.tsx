import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installDomStubs } from "../../store/testing-u2";
import { emptyView, reduceEvents, type ToolItem } from "../../store/agent-reducer";
import { PluginRefusalNote, TranscriptRun } from "./PluginRefusal";
import { pluginRefusalOf, refusalOf } from "./refusal";

const rows = vi.hoisted(() => ({ current: {} as Record<string, unknown> }));
vi.mock("../../store/agents", () => ({ agentRow: (id: string) => rows.current[id] }));
const prefill = vi.hoisted(() => vi.fn());
vi.mock("../../modules/terminal/store", () => ({ prefillTerminal: prefill }));

installDomStubs();
const TEXT = "Permission to use Bash denied by plugin cc-plugin-privacy: This call was refused: it holds the account's address.";
const call = (over: Partial<ToolItem> = {}): ToolItem =>
  ({ type: "tool", key: "k", seq: 1, ts: 1, toolId: "t1", name: "Bash", toolKind: "exec", status: "denied", input: { command: "git log\n" }, output: TEXT, ...over }) as ToolItem;
const show = (item: ToolItem, run: string | undefined = "a1") => render(() => <TranscriptRun.Provider value={() => run}><PluginRefusalNote item={item} /></TranscriptRun.Provider>);

beforeEach(() => {
  rows.current = { a1: { agentId: "a1", repoIds: ["r1"] }, srv: { agentId: "srv", repoIds: ["r1"], location: "server-1" } };
  prefill.mockReset().mockResolvedValue("typed");
});
afterEach(cleanup);

describe("a refusal of a plugin inside the CLI", () => {
  it("is told from an ordinary error and from a refusal of the IDE", () => {
    expect(pluginRefusalOf(TEXT)).toEqual({ tool: "Bash", plugin: "cc-plugin-privacy", reason: "This call was refused: it holds the account's address." });
    for (const other of [undefined, "", "exit 1", `x\n${TEXT}`, "Permission to use Bash denied by plugin : x", "PreToolUse:Bash hook error: INTELY-HARDSTOP: no (hardStop, git.push)"]) expect(pluginRefusalOf(other)).toBeUndefined();
    expect(refusalOf(TEXT)).toBeUndefined();
  });

  it("counts as a blocked call in the transcript; an ordinary error stays one", () => {
    const ev = (seq: number, e: object) => ({ agentId: "a1", seq, ts: seq, turnId: "t", provider: "claude", ...e });
    const of = (output: string) => {
      const view = reduceEvents(emptyView("a1"), [
        ev(1, { kind: "tool.start", toolId: "t1", name: "Bash", toolKind: "exec", input: { command: "git log" } }),
        ev(2, { kind: "tool.result", toolId: "t1", status: "error", output, diff: null, durationMs: 3 }),
      ] as never);
      return (view.items.find((i) => i.type === "tool") as ToolItem).status;
    };
    expect(of(TEXT)).toBe("denied");
    expect(of("exit 1")).toBe("error");
  });
});

describe("<PluginRefusalNote>", () => {
  it("puts the command at the prompt of a terminal in the run's repository on the person's click, not before", async () => {
    show(call());
    expect(screen.getByTestId("plugin-refusal").textContent).toContain("cc-plugin-privacy");
    expect(prefill).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "I'll run it" }));
    await waitFor(() => expect(prefill).toHaveBeenCalledWith({ repoId: "r1" }, "git log\n"));
  });

  it("falls back to the clipboard when the command could not be put there safely", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    prefill.mockResolvedValue("paste");
    show(call());
    fireEvent.click(screen.getByRole("button", { name: "I'll run it" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("git log\n"));
  });

  it("offers no button for a run on a server, a shared transcript or a call that is no command, and nothing for other refusals", () => {
    for (const [item, run] of [[call(), "srv"], [call(), undefined], [call({ name: "Write", toolKind: "edit", input: { file_path: "/a" } }), "a1"]] as const) {
      const r = render(() => <TranscriptRun.Provider value={() => run}><PluginRefusalNote item={item} /></TranscriptRun.Provider>);
      expect(screen.getByTestId("plugin-refusal")).toBeTruthy();
      expect(screen.queryByRole("button")).toBeNull();
      r.unmount();
    }
    show(call({ output: "INTELY-HARDSTOP: no (hardStop, git.push)" }));
    expect(screen.queryByTestId("plugin-refusal")).toBeNull();
  });
});
