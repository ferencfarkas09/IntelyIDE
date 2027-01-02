import { diffLines } from "../components/chat/diffLines";
import type { ToolItem, TranscriptItem } from "./agent-reducer";

/** Events carry a real clock in milliseconds; anything smaller is a replayed or synthetic stamp and measures nothing. */
const FIRST_REAL_MS = 100_000_000_000;

/** One file a turn changed, as the tools reported it. */
export interface TurnFile {
  path: string;
  added: number;
  removed: number;
}

/** What one turn came to: the time from the message to the end, the calls it took and the files it changed. */
export interface TurnWork {
  ms?: number;
  calls: number;
  files: TurnFile[];
}

/** The items of the turn that ends before `end`: from the message of the user (or the turn before it) on. */
function turnStart(items: readonly TranscriptItem[], end: number): number {
  for (let i = end - 1; i >= 0; i--) {
    if (items[i]!.type === "user") return i;
    if (items[i]!.type === "turn") return i + 1;
  }
  return 0;
}

const between = (from: number | undefined, to: number): number | undefined => (from !== undefined && from >= FIRST_REAL_MS && to >= from ? to - from : undefined);

/** The calls of the run itself; those of a subagent belong to the call that started it. */
const ownCall = (item: TranscriptItem): boolean => item.type === "tool" && !item.parentToolId;

/** Lines an edit added and removed. */
export function diffSize(diff: NonNullable<ToolItem["diff"]>): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of diffLines(diff.old ?? "", diff.new)) {
    if (line.kind === "add") added++;
    else if (line.kind === "del") removed++;
  }
  return { added, removed };
}

/** What the turn whose end marker has this key came to. Edits that failed or were refused changed nothing and are left out. */
export function turnWork(items: readonly TranscriptItem[], turnKey: string): TurnWork {
  const end = items.findIndex((i) => i.key === turnKey);
  if (end < 0) return { calls: 0, files: [] };
  const from = turnStart(items, end);
  const files = new Map<string, TurnFile>();
  let calls = 0;
  for (let i = from; i < end; i++) {
    const item = items[i]!;
    if (ownCall(item)) calls++;
    if (item.type !== "tool" || item.status !== "ok" || !item.diff) continue;
    const size = diffSize(item.diff);
    const file = files.get(item.diff.path) ?? { path: item.diff.path, added: 0, removed: 0 };
    files.set(item.diff.path, { ...file, added: file.added + size.added, removed: file.removed + size.removed });
  }
  return { ms: between(items[from]?.ts, items[end]!.ts), calls, files: [...files.values()] };
}

/** Is there anything to say about a turn that ends at `ts` (the items are those up to its end)? */
export function worthTelling(items: readonly TranscriptItem[], ts: number): boolean {
  const from = turnStart(items, items.length);
  if ((between(items[from]?.ts, ts) ?? 0) >= 1000) return true;
  for (let i = from; i < items.length; i++) {
    const item = items[i]!;
    if (item.type === "tool" && item.status === "ok" && item.diff) return true;
  }
  return false;
}

/** The turn at work: when it began (only when that is a real time) and the calls it has made so far. */
export function turnSoFar(items: readonly TranscriptItem[]): { since?: number; calls: number } {
  const from = turnStart(items, items.length);
  let calls = 0;
  for (let i = from; i < items.length; i++) if (ownCall(items[i]!)) calls++;
  const since = items[from]?.ts;
  return { since: since !== undefined && since >= FIRST_REAL_MS ? since : undefined, calls };
}
