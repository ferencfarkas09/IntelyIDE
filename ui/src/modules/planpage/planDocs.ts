// The plans of a run, read from its transcript. No store of its own: the transcript is replayed from the run log
// (`runs/<agentId>.jsonl`), and a plan is the ExitPlanMode request in it, so a finished run reopens with all its plans.
import { isExitPlan, type PermissionItem, type TranscriptItem } from "../../store/agent-reducer";
import type { PermissionMode } from "../../store/agent-types";

export type PlanState = "pending" | "approved" | "revision" | "superseded";

export interface PlanDoc {
  /** `<agentId>:<n>`, n counting the run's ExitPlanMode requests from 1. */
  id: string;
  n: number;
  agentId: string;
  reqId: string;
  text: string;
  truncated: boolean;
  state: PlanState;
  mode?: PermissionMode;
  note?: string;
  createdAt: number;
  item: PermissionItem;
}

/** Newer versions beyond this stay in the run log only; the page says so. */
export const MAX_VERSIONS = 20;

export function plansOf(agentId: string, items: readonly TranscriptItem[]): { plans: PlanDoc[]; older: number } {
  const all = items.filter((i): i is PermissionItem => i.type === "permission" && isExitPlan(i.intent) && typeof i.plan === "string");
  const docs = all.map((item, at): PlanDoc => {
    const later = at < all.length - 1;
    const state: PlanState = item.outcome === "allow" ? "approved" : item.outcome === "deny" ? (later ? "superseded" : "revision") : later ? "superseded" : "pending";
    return { id: `${agentId}:${at + 1}`, n: at + 1, agentId, reqId: item.reqId, text: item.plan ?? "", truncated: !!item.planTruncated, state, mode: item.mode, note: item.feedback, createdAt: item.ts, item };
  });
  const older = Math.max(0, docs.length - MAX_VERSIONS);
  return { plans: docs.slice(older), older };
}
