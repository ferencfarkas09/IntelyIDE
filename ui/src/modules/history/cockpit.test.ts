import { describe, expect, it } from "vitest";
import type { AgentEvent } from "../../store/agent-types";
import { buildCockpit, contextWindow } from "./cockpit";

let seq = 0;
const ev = (kind: Record<string, unknown>): AgentEvent => ({ agentId: "r1", seq: ++seq, ts: 1_000 + seq, provider: "claude", ...kind }) as unknown as AgentEvent;
const tool = (id: string, name: string, toolKind: string, input: unknown, output = "", status = "ok", diff?: unknown) => [
  ev({ kind: "tool.start", toolId: id, name, toolKind, input }),
  ev({ kind: "tool.result", toolId: id, status, output, ...(diff ? { diff } : {}) }),
];
const counts = (input: number, output: number, costUsd?: number) => ({ inputTokens: input, outputTokens: output, cacheRead: 0, cacheWrite: 0, reasoningTokens: 0, ...(costUsd === undefined ? {} : { costUsd }) });
const usage = (perTurn: ReturnType<typeof counts>, cumulative: ReturnType<typeof counts>, extra: Record<string, unknown> = {}) =>
  ev({ kind: "usage", usage: { model: "claude-sonnet-5-5", costBasis: "estimated", perTurn, cumulative, ...extra } });

describe("contextWindow", () => {
  it("knows a window only from an explicit 1M marker, and never guesses 200k from a family name", () => {
    expect(contextWindow("claude-opus-5-5[1m]")).toBe(1_000_000);
    expect(contextWindow("claude-sonnet-5-5-1m")).toBe(1_000_000);
    expect(contextWindow("claude-sonnet-5-5")).toBeUndefined();
    expect(contextWindow("gpt-9")).toBeUndefined();
    expect(contextWindow(undefined)).toBeUndefined();
  });
});

describe("buildCockpit", () => {
  it("counts reads and edits per file and breaks tool calls down", () => {
    const c = buildCockpit([
      ev({ kind: "user.message", messageId: "u1", text: "go", attachments: [{ id: "a", name: "spec.pdf", mime: "application/pdf", size: 2048, kind: "pdf", sha256: "x" }] }),
      ...tool("t1", "Read", "read", { file_path: "src/a.js" }, "x".repeat(100)),
      ...tool("t2", "Read", "read", { file_path: "src/a.js" }, "x".repeat(100)),
      ...tool("t3", "Edit", "edit", { file_path: "src/a.js" }, "", "ok", { path: "src/a.js", old: "a", new: "b" }),
      ...tool("t4", "Bash", "exec", { command: "npm test" }, "boom", "error"),
    ]);
    expect(c.files).toEqual([{ path: "src/a.js", reads: 2, edits: 1, readChars: 200, readers: ["lead"] }]);
    expect(c.tools.map((t) => [t.name, t.calls, t.errors])).toEqual([["Read", 2, 0], ["Bash", 1, 1], ["Edit", 1, 0]]);
    expect(c.toolCalls).toBe(4);
    expect(c.attachments.map((a) => a.name)).toEqual(["spec.pdf"]);
  });

  it("never invents usage: no usage event means no totals, no turn, no per-tool numbers", () => {
    const c = buildCockpit([ev({ kind: "user.message", messageId: "u1", text: "hello there" }), ...tool("t1", "Read", "read", { path: "a" }, "abc")]);
    expect(c.totals).toBeUndefined();
    expect(c.turns).toEqual([]);
    expect(c.tools[0].estTokens).toBeUndefined();
    expect(c.tools[0].estCostUsd).toBeUndefined();
    expect(c.warnings.map((w) => w.kind)).toEqual(["noUsage"]);
    expect(c.context.source).toBe("estimated");
  });

  it("shares each turn's tokens and cost between its tools by size, and leaves cost out when the turn has none", () => {
    const c = buildCockpit([
      ...tool("t1", "Read", "read", { path: "a" }, "x".repeat(300)),
      ...tool("t2", "Bash", "exec", { command: "ls" }, "y".repeat(100)),
      usage(counts(1000, 200, 0.4), counts(1000, 200, 0.4)),
      ...tool("t3", "Read", "read", { path: "b" }, "z".repeat(100)),
      usage(counts(500, 100), counts(1500, 300, 0.4)),
    ]);
    expect(c.turns.map((t) => [t.index, t.tools, t.costUsd])).toEqual([[1, 2, 0.4], [2, 1, undefined]]);
    const read = c.tools.find((t) => t.name === "Read")!;
    const bash = c.tools.find((t) => t.name === "Bash")!;
    expect(read.estCostUsd!).toBeGreaterThan(bash.estCostUsd!);
    expect(read.estCostUsd! + bash.estCostUsd!).toBeCloseTo(0.4, 6);
    expect(read.estTokens! + bash.estTokens!).toBeCloseTo(1200 + 600, 6);
    expect(c.totals).toMatchObject({ inputTokens: 1500, outputTokens: 300, costUsd: 0.4, basis: "estimated" });
  });

  it("takes the window fill from the provider when it reports it, and warns at 80 and 95 percent", () => {
    const at = (used: number) => buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: used, contextSize: 200_000 })]);
    expect(at(100_000).context).toMatchObject({ used: 100_000, size: 200_000, fraction: 0.5, source: "reported" });
    expect(at(100_000).warnings).toEqual([]);
    expect(at(160_000).warnings).toEqual([{ kind: "contextHigh", params: { percent: 80 } }]);
    expect(at(190_000).warnings).toEqual([{ kind: "contextCritical", params: { percent: 95 } }]);
  });

  it("estimates from the text only before any usage, with a window only when it is known", () => {
    const text = "x".repeat(40_000);
    const c = buildCockpit([ev({ kind: "user.message", messageId: "u1", text })], "claude-opus-5-5[1m]");
    expect(c.context).toMatchObject({ used: 10_000, size: 1_000_000, sizeSource: "model", source: "estimated" });
    const unknown = buildCockpit([ev({ kind: "user.message", messageId: "u1", text })], "claude-sonnet-5-5");
    expect(unknown.context).toMatchObject({ used: 10_000, sizeSource: "unknown", source: "estimated" });
    expect(unknown.context.size).toBeUndefined();
    expect(unknown.context.fraction).toBeUndefined();
    expect(buildCockpit([]).context.source).toBe("unknown");
  });

  it("an estimate larger than the window shows no percentage and is no 'over the window' claim", () => {
    const c = buildCockpit([ev({ kind: "user.message", messageId: "u1", text: "x".repeat(4_000_000) })], "claude-opus-5-5[1m]");
    expect(c.context).toMatchObject({ used: 1_000_000, source: "estimated" });
    const big = buildCockpit([ev({ kind: "user.message", messageId: "u1", text: "x".repeat(4_400_000) })], "claude-opus-5-5[1m]");
    expect(big.context.fraction).toBeUndefined();
    expect(big.context.over).toBeUndefined();
    expect(big.warnings).toEqual([]);
  });

  it("uses the real size of the last answer, never the cumulative text (the 1.1M / 200k screenshot)", () => {
    // 1.1M characters of tool output over a run, but the last answer's prompt was 90k tokens in a 200k window
    const c = buildCockpit([
      ...tool("1", "Read", "read", { file_path: "a.js" }, "x".repeat(1_100_000)),
      usage(counts(1, 1), counts(1, 1), { contextUsed: 90_000, contextSize: 200_000 }),
    ], "claude-sonnet-5-5");
    expect(c.context).toMatchObject({ used: 90_000, size: 200_000, sizeSource: "reported", fraction: 0.45, source: "reported" });
    expect(c.context.over).toBeUndefined();
  });

  it("shows a 1M window as 1M, and never 150% when the provider reports more than its window", () => {
    const ok = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 300_000, contextSize: 1_000_000 })], "claude-opus-5-5[1m]");
    expect(ok.context).toMatchObject({ size: 1_000_000, fraction: 0.3 });
    const over = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 1_100_000, contextSize: 200_000 })], "claude-sonnet-5-5");
    expect(over.context).toMatchObject({ used: 1_100_000, size: 200_000, fraction: 1, over: true });
    expect(over.warnings).toEqual([{ kind: "contextOver", params: { used: 1_100_000, size: 200_000 } }]);
  });

  it("falls back to the 1M marker in the model name when no window was reported, and to unknown otherwise", () => {
    const m = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 500_000, model: "claude-opus-5-5[1m]" })]);
    expect(m.context).toMatchObject({ size: 1_000_000, sizeSource: "model", fraction: 0.5 });
    const u = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 50_000 })], "claude-sonnet-5-5");
    expect(u.context).toMatchObject({ used: 50_000, sizeSource: "unknown", source: "reported" });
    expect(u.context.size).toBeUndefined();
    expect(u.context.fraction).toBeUndefined();
  });

  it("does not warn about a high context from an estimate", () => {
    const c = buildCockpit([ev({ kind: "user.message", messageId: "u1", text: "x".repeat(780_000) })], "claude-opus-5-5[1m]");
    expect(c.context.source).toBe("estimated");
    expect(c.warnings).toEqual([]);
  });

  it("marks a compaction with the size before and the first size after, and has no size in between", () => {
    const status = (state: string) => ev({ kind: "status", state });
    const mid = (used?: number) => ev({ kind: "usage", usage: { model: "claude-sonnet-5-5", costBasis: "estimated", perTurn: counts(0, 0), cumulative: counts(1, 1), midTurn: true, contextSize: 200_000, ...(used ? { contextUsed: used } : {}) } });
    const a = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 150_000, contextSize: 200_000 }), status("compacting")]);
    expect(a.compactions).toMatchObject([{ turn: 1, before: 150_000 }]);
    expect(a.compactions[0].after).toBeUndefined();
    expect(a.context).toMatchObject({ source: "unknown", size: 200_000 });
    expect(a.warnings.map((w) => w.kind)).not.toContain("contextHigh");
    const b = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 150_000, contextSize: 200_000 }), status("compacting"), mid(12_000)]);
    expect(b.compactions).toMatchObject([{ before: 150_000, after: 12_000 }]);
    expect(b.context).toMatchObject({ used: 12_000, source: "reported" });
    const c = buildCockpit([usage(counts(1, 1), counts(1, 1), { contextUsed: 150_000, contextSize: 200_000 }), status("compacting"), mid(), usage(counts(1, 1), counts(2, 2), { contextUsed: 20_000, contextSize: 200_000 })]);
    expect(c.compactions).toMatchObject([{ before: 150_000, after: 20_000 }]);
  });

  it("does not count the transcript before a compaction as the estimate", () => {
    const c = buildCockpit([ev({ kind: "user.message", messageId: "u1", text: "x".repeat(40_000) }), ev({ kind: "status", state: "compacting" })]);
    expect(c.context.source).toBe("unknown");
    expect(c.context.used).toBeUndefined();
  });

  it("warns about a large file read again and again, but not about small ones or a single big read", () => {
    const big = "x".repeat(5000);
    const c = buildCockpit([
      ...tool("1", "Read", "read", { file_path: "big.js" }, big),
      ...tool("2", "Read", "read", { file_path: "big.js" }, big),
      ...tool("3", "Read", "read", { file_path: "big.js" }, big),
      ...tool("4", "Read", "read", { file_path: "small.js" }, "x"),
      ...tool("5", "Read", "read", { file_path: "small.js" }, "x"),
      ...tool("6", "Read", "read", { file_path: "small.js" }, "x"),
      ...tool("7", "Read", "read", { file_path: "once.js" }, big),
      usage(counts(1, 1), counts(1, 1)),
    ]);
    expect(c.warnings).toEqual([{ kind: "repeatedReads", params: { path: "big.js", count: 3, tokens: 3750, who: "lead" } }]);
  });
});

describe("repeated reads", () => {
  const big = "x".repeat(5000);
  const read = (id: string, input: Record<string, unknown>, extra: Record<string, unknown> = {}) => [
    ev({ kind: "tool.start", toolId: id, name: "Read", toolKind: "read", input, ...extra }),
    ev({ kind: "tool.result", toolId: id, status: "ok", output: big }),
  ];
  const warns = (events: AgentEvent[]) => buildCockpit([...events, usage(counts(1, 1), counts(1, 1))]).warnings.filter((w) => w.kind === "repeatedReads");

  it("names the reader, the count and about how many tokens it cost", () => {
    const w = warns([...read("1", { file_path: "big.js" }), ...read("2", { file_path: "big.js" }), ...read("3", { file_path: "big.js" })]);
    expect(w).toEqual([{ kind: "repeatedReads", params: { path: "big.js", count: 3, tokens: 3750, who: "lead" } }]);
  });

  it("is not a repeat when the file changed in between", () => {
    const edit = tool("e", "Edit", "edit", { file_path: "big.js" }, "", "ok", { path: "big.js", old: "a", new: "b" });
    expect(warns([...read("1", { file_path: "big.js" }), ...read("2", { file_path: "big.js" }), ...edit, ...read("3", { file_path: "big.js" })])).toEqual([]);
    // but three reads after the change are one again
    expect(warns([...read("1", { file_path: "big.js" }), ...edit, ...read("2", { file_path: "big.js" }), ...read("3", { file_path: "big.js" }), ...read("4", { file_path: "big.js" })])).toHaveLength(1);
  });

  it("is not a repeat when the lead's context was compacted in between", () => {
    const compact = [ev({ kind: "status", state: "compacting" })];
    expect(warns([...read("1", { file_path: "big.js" }), ...read("2", { file_path: "big.js" }), ...compact, ...read("3", { file_path: "big.js" })])).toEqual([]);
  });

  it("does not mix partial reads of different ranges", () => {
    expect(warns([...read("1", { file_path: "big.js", offset: 0, limit: 100 }), ...read("2", { file_path: "big.js", offset: 100, limit: 100 }), ...read("3", { file_path: "big.js", offset: 200, limit: 100 })])).toEqual([]);
    expect(warns([...read("1", { file_path: "big.js", offset: 0, limit: 100 }), ...read("2", { file_path: "big.js", offset: 0, limit: 100 }), ...read("3", { file_path: "big.js", offset: 0, limit: 100 })])).toHaveLength(1);
  });

  it("keeps the lead and a delegate apart: each has a context of its own", () => {
    const task = ev({ kind: "tool.start", toolId: "T", name: "Task", toolKind: "other", input: { subagent_type: "explorer", description: "look around" } });
    const sub = (id: string) => read(id, { file_path: "big.js" }, { parentToolId: "T" });
    expect(warns([task, ...read("1", { file_path: "big.js" }), ...read("2", { file_path: "big.js" }), ...sub("3")])).toEqual([]);
    const w = warns([task, ...sub("3"), ...sub("4"), ...sub("5")]);
    expect(w[0].params).toMatchObject({ who: "explorer", count: 3 });
  });

  it("lists who read each file", () => {
    const task = ev({ kind: "tool.start", toolId: "T", name: "Task", toolKind: "other", input: { subagent_type: "explorer" } });
    const c = buildCockpit([task, ...read("1", { file_path: "a.js" }), ...read("2", { file_path: "a.js" }, { parentToolId: "T" })]);
    expect(c.files[0].readers).toEqual(["lead", "explorer"]);
  });
});
