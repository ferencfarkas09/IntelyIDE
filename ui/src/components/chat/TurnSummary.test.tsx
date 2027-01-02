import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import type { ToolItem, TurnItem } from "../../store/agent-reducer";
import { installDomStubs } from "../../store/testing-u2";
import { ActivityCall } from "./Activity";
import { TurnMarker } from "./Cards";
import { commandPurpose, fmtElapsed } from "./format";

installDomStubs();
afterEach(cleanup);

const turn = (over: Partial<TurnItem> = {}): TurnItem => ({ key: "e", ts: 1, seq: 1, type: "turn", stopReason: "endTurn", ...over }) as TurnItem;
const files = [
  { path: "src/a.ts", added: 12, removed: 3 },
  { path: "src/deep/b.ts", added: 1, removed: 0 },
];

describe("<TurnMarker> what the turn came to", () => {
  it("says the time, the calls and the size of the change, and lists the files on a click", () => {
    render(() => <TurnMarker item={turn()} work={{ ms: 72_000, calls: 8, files }} repoIds={[]} />);
    const line = screen.getByTestId("turn-summary");
    expect(line.textContent).toContain("1 min 12 s");
    expect(line.textContent).toContain("8 calls");
    const toggle = screen.getByRole("button", { name: /2 files/ });
    expect(toggle.textContent).toContain("+13");
    expect(toggle.textContent).toContain("−3");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("list")).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getAllByRole("listitem").map((li) => li.querySelector(".act-call__target")?.textContent)).toEqual(["src/a.ts", "src/deep/b.ts"]);
  });

  it("says why a turn stopped next to what it came to, and stays a plain rule when there is nothing to tell", () => {
    const { unmount } = render(() => <TurnMarker item={turn({ stopReason: "cancelled" })} work={{ ms: 5000, calls: 0, files: [] }} />);
    expect(document.querySelector(".turn-sum__stop")?.textContent).toMatch(/\S/);
    expect(screen.getByTestId("turn-summary").textContent).toContain("5 s");
    unmount();
    render(() => <TurnMarker item={turn()} work={{ ms: 200, calls: 1, files: [] }} />);
    expect(screen.queryByTestId("turn-summary")).toBeNull();
    expect(document.querySelector(".turn-mark")).toBeTruthy();
  });

  it("keeps the step limit and its button above the summary", () => {
    render(() => <TurnMarker item={turn({ stopReason: "maxTurns", steps: 40 })} canContinue onContinue={() => {}} work={{ ms: 90_000, calls: 40, files: [] }} />);
    expect(screen.getByTestId("step-limit")).toBeTruthy();
    expect(screen.getByTestId("turn-summary").textContent).toContain("1 min 30 s");
  });
});

describe("what a command is for", () => {
  const exec = (input: unknown): ToolItem => ({ key: "t", ts: 1, seq: 1, type: "tool", toolId: "t", name: "Bash", toolKind: "exec", status: "ok", summary: "pnpm build", input }) as ToolItem;
  const state = { isOpen: () => undefined, toggle: () => {} };

  it("stands next to the real command, never instead of it", () => {
    render(() => <ActivityCall item={exec({ command: "pnpm build", description: "Build the  web\npart" })} state={state} />);
    const line = screen.getByRole("listitem");
    expect(line.querySelector(".act-call__purpose")?.textContent).toBe("Build the web part");
    expect(line.querySelector(".act-call__target")?.textContent).toBe("pnpm build");
  });

  it("is only read from a command, and only when there is one", () => {
    expect(commandPurpose("exec", { description: "  " })).toBeUndefined();
    expect(commandPurpose("exec", { description: 4 })).toBeUndefined();
    expect(commandPurpose("exec", undefined)).toBeUndefined();
    expect(commandPurpose("read", { description: "Read it" })).toBeUndefined();
    expect(commandPurpose("exec", { description: "x".repeat(500) })).toHaveLength(160);
  });
});

it("counts a running clock in whole seconds", () => {
  expect([fmtElapsed(-5), fmtElapsed(900), fmtElapsed(59_999), fmtElapsed(60_000), fmtElapsed(187_400)]).toEqual(["0 s", "0 s", "59 s", "1 min 0 s", "3 min 7 s"]);
});
