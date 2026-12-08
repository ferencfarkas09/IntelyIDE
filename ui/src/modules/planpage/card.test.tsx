import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PlanApprovalCard } from "../../components/chat/PlanApprovalCard";
import type { PermissionItem } from "../../store/agent-reducer";
import { installDomStubs } from "../../store/testing-u2";

installDomStubs();
const open = vi.fn();
vi.mock("./openers", () => ({ openPlanPage: (...a: unknown[]) => open(...a) }));
vi.mock("../../ipc", () => ({ ipc: { settings: { set: async () => {}, get: async () => ({}) } } }));

import { setPlanPageEnabled } from "./toggle";

const item = (over: Partial<PermissionItem> = {}): PermissionItem => ({
  key: "perm:p1", ts: 1, type: "permission", reqId: "p1", toolId: "t1",
  intent: { class: "other", tool: "ExitPlanMode", summary: "x" },
  options: ["allowOnce", "deny"], plan: "## Plan\n\n1. a", modes: ["ask", "edit", "automatic"], ...over,
});

beforeEach(() => { open.mockClear(); localStorage.clear(); setPlanPageEnabled(true); });
afterEach(cleanup);

describe("the plan card and the Plan view setting", () => {
  it("offers Open plan with a run, opens that run's request, and also from the keyboard", () => {
    render(() => <PlanApprovalCard item={item()} agentId="a1" onAnswer={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Open the plan in its own page" }));
    expect(open).toHaveBeenCalledWith("a1", "p1");
    fireEvent.keyDown(screen.getByRole("group", { name: "Plan approval" }), { key: "P", ctrlKey: true, shiftKey: true });
    expect(open).toHaveBeenCalledTimes(2);
  });
  it("is the plain 1.15 card when the setting says Plain card, or when there is no run to open", () => {
    setPlanPageEnabled(false);
    const { unmount } = render(() => <PlanApprovalCard item={item()} agentId="a1" onAnswer={() => {}} />);
    expect(screen.queryByRole("button", { name: "Open the plan in its own page" })).toBeNull();
    fireEvent.keyDown(screen.getByRole("group", { name: "Plan approval" }), { key: "P", ctrlKey: true, shiftKey: true });
    expect(open).not.toHaveBeenCalled();
    unmount();
    setPlanPageEnabled(true);
    render(() => <PlanApprovalCard item={item()} onAnswer={() => {}} />);
    expect(screen.queryByRole("button", { name: "Open the plan in its own page" })).toBeNull();
  });
  it("offers Open plan on a settled card too", () => {
    render(() => <PlanApprovalCard item={item({ outcome: "allow", mode: "ask" })} agentId="a1" onAnswer={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Open the plan in its own page" }));
    expect(open).toHaveBeenCalledWith("a1", "p1");
  });
  it("never takes the focus from the composer when a plan arrives", async () => {
    const field = document.createElement("textarea");
    document.body.appendChild(field);
    field.focus();
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true }));
    render(() => <PlanApprovalCard item={item()} agentId="a1" onAnswer={() => {}} />);
    await new Promise((r) => requestAnimationFrame(() => r(null)));
    expect(document.activeElement).toBe(field);
    field.remove();
  });
});
