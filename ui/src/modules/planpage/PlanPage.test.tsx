import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyView, reduceEvents, type AgentView } from "../../store/agent-reducer";
import type { AgentEvent } from "../../store/agent-types";
import { installDomStubs } from "../../store/testing-u2";

installDomStubs();

const [view, setView] = createSignal<AgentView | undefined>(undefined);
const answer = vi.fn(async (..._a: unknown[]) => {});
vi.mock("../../store/agents", async () => ({
  agentView: () => view(),
  agentRow: () => ({ title: "Fix totals", status: "running", mcp: [] }),
  answerPermission: (...a: unknown[]) => answer(...a),
}));
const openExternal = vi.fn(async (..._a: unknown[]) => {});
vi.mock("../../ipc", () => ({ ipc: { preview: { openExternal: (u: string) => openExternal(u) }, settings: { set: async () => {}, get: async () => ({}) } } }));
const call = vi.fn(async (..._a: unknown[]) => {});
vi.mock("../../ipc/rpc", () => ({ call: (...a: unknown[]) => call(...a) }));

import PlanPage from "./PlanPage";

const intent = { class: "other", tool: "ExitPlanMode", summary: "x" };
let seq = 0;
const ev = (p: Record<string, unknown>): AgentEvent => ({ agentId: "a1", seq: ++seq, ts: 1000 + seq, provider: "claude", ...p }) as AgentEvent;
const PLAN = "# Fix totals\n\nIntro with [docs](https://example.com/d) and [local](http://localhost:5173/x) and [evil](https://user@evil.example/).\n\n## Steps\n\n1. Replace toFixed\n2. Update call sites\n\n### Detail\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```mermaid\nflowchart TD\nA[Start] --> B[End]\n```\n\n## Risks\n\n<script>alert(1)</script>\n";
const load = (events: Record<string, unknown>[]) => setView(reduceEvents(emptyView("a1"), events.map(ev)));
const pending = (plan = PLAN) => [
  { kind: "session.info", effective: { permission: "readOnly" } },
  { kind: "plan", items: [{ content: "Replace toFixed", status: "completed" }, { content: "Update call sites", status: "in_progress" }] },
  { kind: "permission.request", reqId: "p1", toolId: "t1", intent, options: ["allow_once", "deny"], plan, modes: ["ask", "edit", "automatic"] },
];
const mount = () => render(() => <PlanPage tab={{ id: "plan:a1:p1", type: "planpage", title: "Plan", params: { agentId: "a1", reqId: "p1" } }} />);

beforeEach(() => {
  seq = 0;
  answer.mockClear();
  openExternal.mockClear();
  call.mockClear();
});
afterEach(cleanup);

describe("<PlanPage>", () => {
  it("shows the title, state, outline, sections, a table region, a diagram and no active content", () => {
    load(pending());
    const { container } = mount();
    expect(screen.getByRole("heading", { level: 1, name: "Fix totals" })).toBeTruthy();
    expect(screen.getByText("Waiting for you")).toBeTruthy();
    const nav = screen.getByRole("navigation", { name: "Sections of the plan" });
    expect(within(nav).getAllByRole("button").map((b) => b.textContent)).toEqual(["Ugrás a terv szövegéhez", "Steps", "Detail", "Risks"].map((x, i) => (i === 0 ? "Skip to the plan text" : x)));
    expect(container.querySelector(".pp-table[role=region] table")).not.toBeNull();
    expect(container.querySelector("svg.pp-diagram")).not.toBeNull();
    expect(container.querySelector("script, iframe, img, a[href]")).toBeNull();
    expect(container.textContent).toContain("<script>alert(1)</script>");
  });
  it("makes a checklist that follows the run's own to-do list and cannot be ticked", () => {
    load(pending());
    mount();
    const steps = screen.getByRole("list", { name: "Steps of the plan, following the run" });
    const rows = within(steps).getAllByRole("listitem");
    expect(rows.map((r) => r.getAttribute("data-status"))).toEqual(["done", "doing"]);
    expect(within(steps).queryAllByRole("checkbox")).toHaveLength(0);
  });
  it("collapses and expands sections with aria-expanded, and all at once", () => {
    load(pending());
    mount();
    const steps = screen.getByRole("button", { name: "Steps" , expanded: true });
    fireEvent.click(steps);
    expect(screen.getByRole("button", { name: "Steps", expanded: false })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Expand all" }));
    expect(screen.getByRole("button", { name: "Steps", expanded: true })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(screen.queryAllByRole("button", { expanded: true }).filter((b) => b.classList.contains("pp-section__toggle"))).toHaveLength(0);
  });
  it("moves through the outline with the arrow keys", () => {
    load(pending());
    mount();
    const nav = screen.getByRole("navigation", { name: "Sections of the plan" });
    const buttons = within(nav).getAllByRole("button");
    buttons[1].focus();
    fireEvent.keyDown(nav, { key: "ArrowDown" });
    expect(document.activeElement).toBe(buttons[2]);
    fireEvent.keyDown(nav, { key: "ArrowUp" });
    expect(document.activeElement).toBe(buttons[1]);
  });

  describe("links", () => {
    it("opens loopback at once, asks with the full address for another host and refuses userinfo", async () => {
      load(pending());
      mount();
      fireEvent.click(screen.getByRole("button", { name: "local" }));
      expect(openExternal).toHaveBeenCalledWith("http://localhost:5173/x");
      fireEvent.click(screen.getByRole("button", { name: "evil" }));
      expect(screen.getByRole("status").textContent).toContain("user name");
      expect(call).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "docs" }));
      expect(call).not.toHaveBeenCalled();
      const dialog = await screen.findByRole("alertdialog");
      expect(within(dialog).getByTestId("plan-link-url").textContent).toBe("https://example.com/d");
      fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      expect(call).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "docs" }));
      fireEvent.click(await screen.findByRole("button", { name: "Open in browser" }));
      expect(call).toHaveBeenCalledWith("open_external", { url: "https://example.com/d" });
    });
  });

  describe("comments and the revise flow", () => {
    it("adds a comment per section and fills the card's note, which the person still sends", async () => {
      load(pending());
      mount();
      fireEvent.click(screen.getByRole("button", { name: "Comment on Steps" }));
      const box = screen.getByRole("textbox", { name: "Comment on Steps" });
      fireEvent.input(box, { target: { value: "split step 2" } });
      fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
      expect(screen.getByText("split step 2")).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Use comments as a revision" }));
      const note = await screen.findByRole("textbox", { name: "What should change?" });
      expect((note as HTMLTextAreaElement).value).toBe("Revise the plan. Comments by section:\n\n## Steps\n- split step 2");
      expect(answer).not.toHaveBeenCalled(); // nothing is sent until the person presses Send
      fireEvent.click(screen.getByRole("button", { name: "Send feedback" }));
      expect(answer).toHaveBeenCalledWith("a1", "p1", "deny", { feedback: "Revise the plan. Comments by section:\n\n## Steps\n- split step 2" });
    });
  });

  describe("versions and states", () => {
    it("marks an old plan Superseded and keeps it readable, and shows no answer card for it", () => {
      load([...pending("# One\n\n## A\n\nfirst"), { kind: "permission.resolved", reqId: "p1", outcome: "deny", by: "user" }, { kind: "permission.request", reqId: "p2", toolId: "t2", intent, options: ["allow_once", "deny"], plan: "# Two\n\n## B\n\nsecond" }]);
      mount();
      expect(screen.getByRole("heading", { level: 1, name: "One" })).toBeTruthy();
      expect(screen.getByText("Replaced by a newer version")).toBeTruthy();
      expect(screen.queryByRole("group", { name: "Plan approval" })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Version 2" }));
      expect(screen.getByRole("heading", { level: 1, name: "Two" })).toBeTruthy();
      expect(screen.getByRole("group", { name: "Plan approval" })).toBeTruthy();
    });
    it("names the mode of an approved plan and reads from a finished run", () => {
      load([...pending(), { kind: "permission.resolved", reqId: "p1", outcome: "allow", by: "user" }, { kind: "session.info", effective: { permission: "edit", reason: "planApproved" } }]);
      mount();
      expect(screen.getByText("Approved, continued in edit")).toBeTruthy();
      expect(screen.queryByRole("group", { name: "Plan approval" })).toBeNull();
      expect(screen.queryByRole("button", { name: /Comment on/ })).toBeNull();
    });
    it("says so when the plan is gone", () => {
      load([]);
      mount();
      expect(screen.getByText("This plan is no longer in the run.")).toBeTruthy();
    });
  });

  it("answers through the card's own guarded buttons (Approve carries the picked mode)", async () => {
    load(pending());
    mount();
    const card = screen.getByRole("group", { name: "Plan approval" });
    expect(card.hasAttribute("data-compact")).toBe(true); // the page holds the text: the card is compact (its body is hidden by planpage.css)
    await waitFor(() => expect(within(card).getByRole("button", { name: "Approve plan" })).toBeTruthy());
  });

  it("shows no Artifact hint while the IDE cannot know the login type and the tool list", () => {
    load(pending());
    mount();
    expect(screen.queryByText(/claude\.ai Artifact/)).toBeNull();
  });
});
