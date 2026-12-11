import { describe, expect, it } from "vitest";
import { emptyView, reduceEvents, type TranscriptItem } from "../../store/agent-reducer";
import type { AgentEvent } from "../../store/agent-types";
import { buildRevision, MAX_REVISION_BYTES } from "./comments";
import { artifactFacts, showArtifactHint } from "./hint";
import { classifyLink } from "./links";
import { MAX_VERSIONS, plansOf } from "./planDocs";
import { MAX_SECTIONS, parsePlan } from "./sections";
import { stepStatuses } from "./steps";

describe("parsePlan: sections and outline", () => {
  const PLAN = "# Fix totals\n\nIntro text.\n\n## Context\n\nWhy.\n\n### Detail\n\nMore.\n\n#### Deep\n\ntext\n\n## Steps\n\n1. Replace `toFixed`\n2. Update **call** sites\n\n## Risks\n\n- one\n- two\n";
  it("takes the first # as the title and splits at ## and ###", () => {
    const p = parsePlan(PLAN);
    expect(p.title).toBe("Fix totals");
    expect(p.lead).toEqual([{ kind: "md", raw: "Intro text.\n\n" }]);
    expect(p.sections.map((s) => [s.depth, s.title])).toEqual([[2, "Context"], [3, "Detail"], [2, "Steps"], [2, "Risks"]]);
    // a #### heading stays inside its section as markdown
    expect(JSON.stringify(p.sections[1].blocks)).toContain("#### Deep");
  });
  it("turns an ordered list under a Steps heading (en or hu) and any task list into steps, not other lists", () => {
    const p = parsePlan(PLAN);
    expect(p.steps.map((s) => s.text)).toEqual(["Replace toFixed", "Update call sites"]);
    expect(p.sections[3].blocks[0].kind).toBe("md"); // Risks: a plain list stays markdown
    expect(parsePlan("## Lépések\n\n1. egy\n2. kettő").steps).toHaveLength(2);
    const tasks = parsePlan("## Anything\n\n- [x] done one\n- [ ] open one");
    expect(tasks.steps).toMatchObject([{ text: "done one", checked: true }, { text: "open one", checked: false }]);
    expect(tasks.steps.map((s) => s.key)).toEqual(["step-0", "step-1"]);
  });
  it("finds mermaid and flow fences as diagrams and leaves other fences alone", () => {
    const p = parsePlan("## D\n\n```mermaid\nflowchart TD\nA-->B\n```\n\n```ts\nconst a = 1;\n```\n\n```flow\ngraph LR\nA-->B\n```");
    expect(p.sections[0].blocks.map((b) => b.kind)).toEqual(["diagram", "md", "diagram"]);
  });
  it("caps the sections and says so, and never loses text", () => {
    const many = Array.from({ length: MAX_SECTIONS + 30 }, (_, i) => `## S${i}\n\nbody ${i}\n`).join("\n");
    const p = parsePlan(many);
    expect(p.sections).toHaveLength(MAX_SECTIONS);
    expect(p.more).toBe(true);
    expect(JSON.stringify(p.sections[MAX_SECTIONS - 1].blocks)).toContain(`## S${MAX_SECTIONS + 29}`);
  });
  it("copes with empty text, a 64 KiB run of '<' and a thousand headings", () => {
    expect(parsePlan("").sections).toEqual([]);
    expect(() => parsePlan("<".repeat(64 * 1024))).not.toThrow();
    expect(parsePlan("#".repeat(1000)).sections).toEqual([]);
    expect(parsePlan("## a\n".repeat(1000)).sections.length).toBe(MAX_SECTIONS);
  });
});

describe("stepStatuses: the checklist follows the run", () => {
  const steps = parsePlan("## Steps\n\n1. Replace toFixed\n2. Update call sites\n3. Run the tests").steps;
  it("matches TodoWrite entries by normalised text", () => {
    const s = stepStatuses(steps, [{ content: "Run the tests!", status: "pending" }, { content: "replace  `toFixed`", status: "done" }, { content: "Update call sites", status: "inProgress" }], false);
    expect([...s.values()]).toEqual(["done", "doing", "todo"]);
  });
  it("falls back to order when the counts agree, and marks open entries skipped once the run ended", () => {
    const s = stepStatuses(steps, [{ content: "a", status: "done" }, { content: "b", status: "pending" }, { content: "c", status: "pending" }], true);
    expect([...s.values()]).toEqual(["done", "skipped", "skipped"]);
  });
  it("guesses nothing without a match or without a to-do list", () => {
    expect([...stepStatuses(steps, [{ content: "unrelated", status: "done" }], false).values()]).toEqual(["unknown", "unknown", "unknown"]);
    expect([...stepStatuses(steps, undefined, false).values()]).toEqual(["unknown", "unknown", "unknown"]);
  });
});

describe("classifyLink", () => {
  const kind = (u: string) => classifyLink(u).kind;
  it("opens loopback addresses directly and asks for every other https host", () => {
    expect(kind("http://localhost:5173/x")).toBe("loopback");
    expect(kind("http://127.0.0.1:3000")).toBe("loopback");
    expect(kind("http://[::1]:8080/")).toBe("loopback");
    expect(classifyLink("https://example.com/a?b=c")).toMatchObject({ kind: "confirm", host: "example.com", url: "https://example.com/a?b=c" });
  });
  it("refuses userinfo tricks, lookalike hosts, schemes and hidden characters", () => {
    expect(classifyLink("https://127.0.0.1" + "@evil.com/")).toEqual({ kind: "inert", reason: "userinfo" });
    expect(classifyLink("https://localhost:x" + "@evil.com/")).toEqual({ kind: "inert", reason: "userinfo" });
    expect(kind("https://localhost.evil.com/")).toBe("confirm"); // not loopback: asks, showing the whole URL
    expect(kind("https://127.0.0.1.evil.com/")).toBe("confirm");
    for (const bad of ["javascript:alert(1)", "data:text/html,<script>1</script>", "vbscript:x", "file:///etc/passwd", "mailto:a@b.c", "ftp://x.test"]) expect(classifyLink(bad)).toEqual({ kind: "inert", reason: "scheme" });
    expect(classifyLink("http://example.com/")).toEqual({ kind: "inert", reason: "http" });
    expect(classifyLink("https://exa\u202emple.com/")).toEqual({ kind: "inert", reason: "chars" });
    expect(classifyLink("https://a.test/\u200b")).toEqual({ kind: "inert", reason: "chars" });
    expect(classifyLink("/relative/path")).toEqual({ kind: "inert", reason: "invalid" });
    expect(classifyLink("https://" + "a".repeat(3000) + ".com")).toEqual({ kind: "inert", reason: "invalid" });
  });
  it("shows an IDN homograph as its punycode so the person sees what the browser gets", () => {
    const v = classifyLink("https://аpple.com/") as { kind: string; host: string; url: string };
    expect(v.kind).toBe("confirm");
    expect(v.host).toMatch(/^xn--/);
    expect(v.url).toContain("xn--");
  });
});

describe("buildRevision", () => {
  it("quotes comments by section in one capped message", () => {
    const text = buildRevision([{ id: 1, section: "Steps", text: "split step 2" }, { id: 2, section: "Steps", text: "add a test" }, { id: 3, section: "Risks", text: "what about\nrollback?" }]);
    expect(text).toBe("Revise the plan. Comments by section:\n\n## Steps\n- split step 2\n- add a test\n\n## Risks\n- what about rollback?");
  });
  it("strips control and bidi characters and stays within 8 KiB", () => {
    const text = buildRevision([{ id: 1, section: "A\u202e", text: "x\u0000y\u200bz" }]);
    expect(text).toContain("## A\n- xyz");
    const big = buildRevision(Array.from({ length: 50 }, (_, i) => ({ id: i, section: `S${i}`, text: "é".repeat(2000) })));
    expect(new TextEncoder().encode(big).length).toBeLessThanOrEqual(MAX_REVISION_BYTES);
    expect(big.endsWith("…")).toBe(true);
  });
});

describe("plansOf: plans come from the run log", () => {
  const intent = { class: "other", tool: "ExitPlanMode", summary: "x" };
  let seq = 0;
  const ev = (p: Record<string, unknown>): AgentEvent => ({ agentId: "a1", seq: ++seq, ts: 1000 + seq, provider: "claude", ...p }) as AgentEvent;
  const log: AgentEvent[] = [
    ev({ kind: "permission.request", reqId: "p1", toolId: "t1", intent, options: ["allow_once", "deny"], plan: "# One\n\n## Steps\n\n1. a" }),
    ev({ kind: "permission.resolved", reqId: "p1", outcome: "deny", by: "user" }),
    ev({ kind: "permission.request", reqId: "p2", toolId: "t2", intent, options: ["allow_once", "deny"], plan: "# Two", planTruncated: true }),
    ev({ kind: "permission.resolved", reqId: "p2", outcome: "allow", by: "user" }),
    ev({ kind: "permission.request", reqId: "p3", toolId: "t3", intent, options: ["allow_once", "deny"], plan: "# Three" }),
    ev({ kind: "permission.request", reqId: "x", toolId: "t4", intent: { class: "exec", summary: "ls" }, options: ["deny"] }),
  ];
  it("replays a finished run into versions with their states (a reopened run shows its plans)", () => {
    const view = reduceEvents(emptyView("a1"), log);
    const { plans, older } = plansOf("a1", view.items);
    expect(older).toBe(0);
    expect(plans.map((p) => [p.id, p.state, p.truncated])).toEqual([["a1:1", "superseded", false], ["a1:2", "approved", true], ["a1:3", "pending", false]]);
  });
  it("calls a refused last plan a revision, and bounds the versions listed", () => {
    const view = reduceEvents(emptyView("a1"), log.slice(0, 2));
    expect(plansOf("a1", view.items).plans[0].state).toBe("revision");
    const many: TranscriptItem[] = Array.from({ length: MAX_VERSIONS + 5 }, (_, i) => ({ key: `perm:${i}`, ts: i, type: "permission", reqId: `r${i}`, toolId: "t", intent, options: [], plan: "x" }) as TranscriptItem);
    const r = plansOf("a1", many);
    expect(r.plans).toHaveLength(MAX_VERSIONS);
    expect(r.older).toBe(5);
    expect(r.plans[0].n).toBe(6);
  });
});

describe("the Artifact hint (option B)", () => {
  it("shows only when mode, login and tool are all known to be right, and today they are not all known", () => {
    expect(showArtifactHint({ mode: "ask", claudeAiLogin: true, toolListed: true })).toBe(true);
    for (const f of [{ mode: "automatic", claudeAiLogin: true, toolListed: true }, { mode: "ask", claudeAiLogin: false, toolListed: true }, { mode: "ask", claudeAiLogin: true, toolListed: false }, { mode: "ask", claudeAiLogin: undefined, toolListed: true }, { mode: "ask", claudeAiLogin: true, toolListed: undefined }, { mode: undefined, claudeAiLogin: true, toolListed: true }]) expect(showArtifactHint(f)).toBe(false);
    expect(showArtifactHint(artifactFacts("ask"))).toBe(false);
  });
});
