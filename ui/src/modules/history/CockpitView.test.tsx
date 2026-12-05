import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentEvent } from "../../store/agent-types";

const store = vi.hoisted(() => ({ events: [] as unknown[] }));
vi.mock("../inspector/runEvents", () => ({ loadRunLog: async () => {}, runLog: () => ({ status: "ready", events: store.events }) }));

import CockpitView from "./CockpitView";

let seq = 0;
const ev = (kind: Record<string, unknown>): AgentEvent => ({ agentId: "r1", seq: ++seq, ts: 1_000 + seq, provider: "claude", ...kind }) as unknown as AgentEvent;
const counts = { inputTokens: 1, outputTokens: 1, cacheRead: 0, cacheWrite: 0, reasoningTokens: 0 };
const usage = (extra: Record<string, unknown>) => ev({ kind: "usage", usage: { model: "claude-sonnet-5-5", costBasis: "estimated", perTurn: counts, cumulative: counts, ...extra } });
const read = (id: string, path: string, output = "x") => [ev({ kind: "tool.start", toolId: id, name: "Read", toolKind: "read", input: { file_path: path } }), ev({ kind: "tool.result", toolId: id, status: "ok", output })];

beforeEach(() => {
  seq = 0;
  store.events = [];
});
afterEach(cleanup);

describe("CockpitView context window", () => {
  it("shows the real size of the last answer against the reported window, not 1.1M / 200k / 150%", () => {
    store.events = [...read("1", "a.js", "x".repeat(1_100_000)), usage({ contextUsed: 90_000, contextSize: 200_000 })];
    render(() => <CockpitView runId="r1" model="claude-sonnet-5-5" />);
    expect(screen.getByText(/90,000 of 200K tokens \(45%\)/)).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/150%/);
  });

  it("shows 1M for a 1M window", () => {
    store.events = [usage({ contextUsed: 300_000, contextSize: 1_000_000, model: "claude-opus-5-5[1m]" })];
    render(() => <CockpitView runId="r1" />);
    expect(screen.getByText(/of 1M tokens|of 1,000,000 tokens/)).toBeTruthy();
  });

  it("says 'over the reported window' instead of a percentage when the provider reports more than the window", () => {
    store.events = [usage({ contextUsed: 1_100_000, contextSize: 200_000 })];
    render(() => <CockpitView runId="r1" />);
    expect(screen.getAllByText(/over the reported window/).length).toBeGreaterThan(0);
    expect(document.body.textContent).not.toMatch(/\d+%/);
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("shows an unknown window as unknown and an estimate as an estimate", () => {
    store.events = [ev({ kind: "user.message", messageId: "u", text: "x".repeat(40_000) })];
    render(() => <CockpitView runId="r1" model="claude-sonnet-5-5" />);
    expect(screen.getByText(/About 10,000 tokens \(estimate\)/)).toBeTruthy();
    expect(screen.getByText(/Window: unknown/)).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/200K/);
  });

  it("shows where the context was compacted and the size after", () => {
    store.events = [usage({ contextUsed: 150_000, contextSize: 200_000 }), ev({ kind: "status", state: "compacting" }), usage({ contextUsed: 12_000, contextSize: 200_000, midTurn: true })];
    render(() => <CockpitView runId="r1" />);
    expect(screen.getByText(/Compacted after turn 1: 150K → 12,000/)).toBeTruthy();
  });
});

describe("CockpitView paths", () => {
  const long = "packages/very-long-package-name/src/modules/some/deeply/nested/directory/structure/ComponentWithAVeryLongName.test.tsx";

  it("keeps the whole path in the tooltip, wraps it in the detail and copies it", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    store.events = [...read("1", long), usage({})];
    const { container } = render(() => <CockpitView runId="r1" />);
    const summary = container.querySelector("summary.cp__fsum") as HTMLElement;
    expect(summary.getAttribute("title")).toBe(long);
    expect(container.querySelector(".cp__full")?.textContent).toBe(long);
    fireEvent.click(screen.getByRole("button", { name: "Copy path" }));
    expect(writeText).toHaveBeenCalledWith(long);
  });

  it("says who read what and what it cost in a repeated-read warning", () => {
    const big = "x".repeat(5000);
    store.events = [...read("1", long, big), ...read("2", long, big), ...read("3", long, big), usage({})];
    render(() => <CockpitView runId="r1" />);
    expect(screen.getByText(/read 3 times in the same range by the lead, about 3,750 tokens in all \(estimate\)/)).toBeTruthy();
  });
});
