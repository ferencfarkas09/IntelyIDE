// The checklist follows the run: each step takes its status from the agent's own TodoWrite plan, matched by text (then by
// order when the counts agree). Without a match nothing is guessed; the step shows the source's own box, read-only.
import type { PlanEntry } from "../../store/agent-reducer";
import type { StepItem } from "./sections";

export type StepStatus = "todo" | "doing" | "done" | "skipped" | "unknown";

export const normaliseStep = (s: string): string => s.toLowerCase().normalize("NFKC").replace(/[^\p{L}\p{N}]+/gu, " ").trim();

export function stepStatuses(steps: readonly StepItem[], todo: readonly PlanEntry[] | undefined, runEnded: boolean): Map<string, StepStatus> {
  const out = new Map<string, StepStatus>();
  for (const s of steps) out.set(s.key, "unknown");
  if (!todo?.length || !steps.length) return out;
  const status = (e: PlanEntry): StepStatus => (e.status === "done" ? "done" : e.status === "inProgress" ? "doing" : runEnded ? "skipped" : "todo");
  const used = new Set<number>();
  const matched = new Map<string, number>();
  for (const s of steps) {
    const want = normaliseStep(s.text);
    if (!want) continue;
    const at = todo.findIndex((e, i) => !used.has(i) && normaliseStep(e.content) === want);
    if (at >= 0) {
      used.add(at);
      matched.set(s.key, at);
    }
  }
  if (matched.size < steps.length && steps.length === todo.length) {
    steps.forEach((s, i) => out.set(s.key, status(todo[i])));
    return out;
  }
  for (const [key, at] of matched) out.set(key, status(todo[at]));
  return out;
}
