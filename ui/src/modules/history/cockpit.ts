// Context cockpit model: what a run's context holds, folded from its events. Pure and client-side: every number comes
// from an event or is labelled an estimate, and a missing usage event gives `undefined`, never a zero.
import type { AgentEvent, AttachmentRef, CostBasis, ToolKind } from "../../store/agent-types";

export interface FileStat {
  path: string;
  reads: number;
  edits: number;
  /** Characters the read results brought into the context. */
  readChars: number;
  /** Who read it: the lead ("lead") and delegates (their label), in the order they first read it. */
  readers: string[];
}

export interface ToolStat {
  name: string;
  kind: ToolKind;
  calls: number;
  errors: number;
  /** Characters of input and output: the weight the estimates are shared by. */
  chars: number;
  /** Estimated share of the run's tokens and cost (shared out by `chars` within each turn); absent when no turn had usage. */
  estTokens?: number;
  estCostUsd?: number;
}

export interface TurnStat {
  index: number;
  tools: number;
  inputTokens?: number;
  outputTokens?: number;
  cacheRead?: number;
  costUsd?: number;
  /** The context size the provider reported at the end of this turn. */
  contextUsed?: number;
}

export type ContextSource = "reported" | "estimated" | "unknown";

export interface ContextFill {
  used?: number;
  size?: number;
  /** Where the window comes from: what the provider reported, an explicit 1M marker in the model name, or nowhere. */
  sizeSource: "reported" | "model" | "unknown";
  /** 0..1, only when both are known and for a reported size. Never above 1: see `over`. */
  fraction?: number;
  /** The provider reported more than its own window: a data problem, shown as such instead of a percentage. */
  over?: boolean;
  source: ContextSource;
}

/** A compaction of the lead's context: the size before it, and the first size reported after it. */
export interface Compaction {
  seq: number;
  ts: number;
  /** Turns finished before it. */
  turn: number;
  before?: number;
  after?: number;
}

export type WarningKind = "contextHigh" | "contextCritical" | "contextOver" | "repeatedReads" | "noUsage";

export interface CockpitWarning {
  kind: WarningKind;
  /** Values for the message: the percentage, or the file and its read count. */
  params: Record<string, string | number>;
}

export interface Cockpit {
  files: FileStat[];
  tools: ToolStat[];
  turns: TurnStat[];
  attachments: AttachmentRef[];
  context: ContextFill;
  compactions: Compaction[];
  totals?: { inputTokens: number; outputTokens: number; cacheRead: number; cacheWrite: number; costUsd?: number; basis: CostBasis; model: string };
  warnings: CockpitWarning[];
  toolCalls: number;
}

export const WARN_FRACTION = 0.8;
export const CRITICAL_FRACTION = 0.95;
/** A file read this many times, each time with at least `LARGE_READ_CHARS`, is "many repeated large reads". */
export const REPEAT_READS = 3;
export const LARGE_READ_CHARS = 4_000;
/** Rough characters per token for the text-based estimate. */
const CHARS_PER_TOKEN = 4;

/**
 * The window of a model, only when its name says so (`[1m]`, `-1m` or `1m-context` is the 1M window). No window is guessed
 * from a family name: the provider reports the real one (`contextSize`), and without either the window is unknown.
 */
export function contextWindow(model: string | undefined): number | undefined {
  if (!model) return undefined;
  return /(\[1m\]|-1m\b|1m-context)/.test(model.toLowerCase()) ? 1_000_000 : undefined;
}

/** Tokens a text of this many characters is about (the estimate used for reads, always labelled as one). */
export const estimateTokens = (chars: number): number => Math.round(chars / CHARS_PER_TOKEN);

/** Input keys that narrow a read to a part of a file; reads with different values are different reads. */
const RANGE_KEYS = ["offset", "limit", "start_line", "end_line", "startLine", "endLine", "line", "lines", "range", "view_range", "pages"] as const;

function rangeKey(input: unknown): string {
  if (typeof input !== "object" || input === null) return "all";
  const o = input as Record<string, unknown>;
  const parts = RANGE_KEYS.filter((k) => o[k] !== undefined && o[k] !== null).map((k) => `${k}=${JSON.stringify(o[k])}`);
  return parts.length ? parts.join("&") : "all";
}

const PATH_KEYS = ["file_path", "filePath", "path", "notebook_path", "file"] as const;

function inputPath(input: unknown): string | undefined {
  if (typeof input !== "object" || input === null) return undefined;
  for (const k of PATH_KEYS) {
    const v = (input as Record<string, unknown>)[k];
    if (typeof v === "string" && v) return v;
  }
  return undefined;
}

const size = (v: unknown): number => {
  if (v === undefined || v === null) return 0;
  try {
    return typeof v === "string" ? v.length : JSON.stringify(v).length;
  } catch {
    return 0;
  }
};

interface Open {
  name: string;
  kind: ToolKind;
  path?: string;
  chars: number;
  range: string;
  /** The delegate that ran it (a tool id of the lead), else the lead. */
  owner: string;
}

/** The reads of one file by one reader of one range, since the file last changed or the reader's context was compacted. */
interface ReadRun {
  path: string;
  owner: string;
  count: number;
  chars: number;
}

const LEAD = "lead";

export function buildCockpit(events: readonly AgentEvent[], model?: string): Cockpit {
  const files = new Map<string, FileStat>();
  const tools = new Map<string, ToolStat>();
  const open = new Map<string, Open>();
  const attachments: AttachmentRef[] = [];
  const turns: TurnStat[] = [];
  // Tools of the turn in progress, with their weight: shared out when the turn's usage arrives.
  let pending: { name: string; chars: number }[] = [];
  let totals: Cockpit["totals"];
  let reported: { used?: number; size?: number } = {};
  const compactions: Compaction[] = [];
  const readRuns = new Map<string, ReadRun>();
  // a delegate's label, from the tool call that started it
  const labels = new Map<string, string>();
  const labelOf = (owner: string): string => (owner === LEAD ? LEAD : (labels.get(owner) ?? owner));
  let sawUsage = false;
  /** The first size reported after a compaction is the size after it. */
  const settle = () => {
    const last = compactions[compactions.length - 1];
    if (last && last.after === undefined && reported.used !== undefined) last.after = reported.used;
  };
  let textChars = 0;
  let toolCalls = 0;
  let usedModel = model;

  const fileOf = (path: string): FileStat => {
    let f = files.get(path);
    if (!f) files.set(path, (f = { path, reads: 0, edits: 0, readChars: 0, readers: [] }));
    return f;
  };

  for (const e of events) {
    switch (e.kind) {
      case "user.message":
        textChars += e.text.length;
        for (const a of e.attachments ?? []) attachments.push(a);
        break;
      case "text.done":
        textChars += e.text.length;
        break;
      case "tool.start": {
        toolCalls += 1;
        const path = inputPath(e.input);
        const chars = size(e.input);
        const owner = e.parentToolId || LEAD;
        if (typeof e.input === "object" && e.input !== null) {
          const i = e.input as Record<string, unknown>;
          const label = [i.subagent_type, i.description].find((v) => typeof v === "string" && v);
          if (label) labels.set(e.toolId, String(label).slice(0, 60));
        }
        open.set(e.toolId, { name: e.name, kind: e.toolKind, path, chars, range: rangeKey(e.input), owner });
        let s = tools.get(e.name);
        if (!s) tools.set(e.name, (s = { name: e.name, kind: e.toolKind, calls: 0, errors: 0, chars: 0 }));
        s.calls += 1;
        s.chars += chars;
        pending.push({ name: e.name, chars });
        textChars += chars;
        break;
      }
      case "tool.result": {
        const o = open.get(e.toolId);
        if (!o) break;
        const out = size(e.output);
        const s = tools.get(o.name);
        if (s) {
          s.chars += out;
          if (e.status === "error") s.errors += 1;
        }
        const last = [...pending].reverse().find((p) => p.name === o.name);
        if (last) last.chars += out;
        textChars += out;
        const path = e.diff?.path ?? o.path;
        if (path && e.status === "ok") {
          if (o.kind === "read") {
            const f = fileOf(path);
            f.reads += 1;
            f.readChars += out;
            const who = labelOf(o.owner);
            if (!f.readers.includes(who)) f.readers.push(who);
            const key = `${o.owner}\0${path}\0${o.range}`;
            const run = readRuns.get(key) ?? { path, owner: o.owner, count: 0, chars: 0 };
            run.count += 1;
            run.chars += out;
            readRuns.set(key, run);
          } else if (o.kind === "edit" || o.kind === "delete" || o.kind === "move" || e.diff) {
            fileOf(path).edits += 1;
            // the file changed: reading it again is not a repeat
            for (const [k, r] of readRuns) if (r.path === path) readRuns.delete(k);
          }
        }
        break;
      }
      case "status":
        if (e.state === "compacting") {
          compactions.push({ seq: e.seq, ts: e.ts, turn: turns.length, ...(reported.used !== undefined ? { before: reported.used } : {}) });
          // the lead's earlier reads left its context: reading those files again is not a repeat
          for (const [k, r] of readRuns) if (r.owner === LEAD) readRuns.delete(k);
          // the old size is gone; the new one is reported with the compaction or after the next answer
          reported = { size: reported.size };
        }
        break;
      case "usage": {
        const u = e.usage;
        sawUsage = true;
        // a context update during the turn is not a turn: it carries no counts of its own, only the new size
        if (u.midTurn) {
          reported = { used: u.contextUsed ?? undefined, size: u.contextSize ?? reported.size };
          settle();
          break;
        }
        usedModel = u.model || usedModel;
        const turn: TurnStat = {
          index: turns.length + 1,
          tools: pending.length,
          inputTokens: u.perTurn.inputTokens,
          outputTokens: u.perTurn.outputTokens,
          cacheRead: u.perTurn.cacheRead,
          ...(u.perTurn.costUsd != null ? { costUsd: u.perTurn.costUsd } : {}),
          ...(u.contextUsed != null ? { contextUsed: u.contextUsed } : {}),
        };
        turns.push(turn);
        const weight = pending.reduce((n, p) => n + p.chars, 0);
        if (weight > 0) {
          const tokens = (u.perTurn.inputTokens ?? 0) + (u.perTurn.outputTokens ?? 0);
          for (const p of pending) {
            const s = tools.get(p.name);
            if (!s) continue;
            const share = p.chars / weight;
            s.estTokens = (s.estTokens ?? 0) + tokens * share;
            if (u.perTurn.costUsd != null) s.estCostUsd = (s.estCostUsd ?? 0) + u.perTurn.costUsd * share;
          }
        }
        pending = [];
        totals = { inputTokens: u.cumulative.inputTokens, outputTokens: u.cumulative.outputTokens, cacheRead: u.cumulative.cacheRead, cacheWrite: u.cumulative.cacheWrite, ...(u.cumulative.costUsd != null ? { costUsd: u.cumulative.costUsd } : {}), basis: u.costBasis, model: u.model };
        if (u.contextUsed != null || u.contextSize != null) reported = { used: u.contextUsed ?? reported.used, size: u.contextSize ?? reported.size };
        settle();
        break;
      }
      default:
        break;
    }
  }

  // The window: what the provider reported, else an explicit 1M marker in the model name, else unknown (never a family guess).
  const modelWindow = contextWindow(usedModel);
  const windowSize = reported.size ?? modelWindow;
  const sizeSource: ContextFill["sizeSource"] = reported.size !== undefined ? "reported" : modelWindow !== undefined ? "model" : "unknown";
  // The used part: what the provider reported for the last answer. Only when no answer was ever reported, and no compaction
  // happened, a text estimate of the whole transcript (labelled as one); after a compaction the size is unknown until reported.
  let context: ContextFill;
  if (reported.used !== undefined) context = { used: reported.used, size: windowSize, sizeSource, source: "reported" };
  else if (textChars > 0 && !sawUsage && compactions.length === 0) context = { used: estimateTokens(textChars), size: windowSize, sizeSource, source: "estimated" };
  else context = { size: windowSize, sizeSource, source: "unknown" };
  if (context.used !== undefined && context.size) {
    const raw = context.used / context.size;
    if (context.source === "reported") {
      context.fraction = Math.min(1, raw);
      if (raw > 1) context.over = true;
    } else if (raw <= 1) context.fraction = raw;
  }

  const warnings: CockpitWarning[] = [];
  if (context.over) warnings.push({ kind: "contextOver", params: { used: context.used ?? 0, size: context.size ?? 0 } });
  else if (context.source === "reported" && context.fraction !== undefined && context.fraction >= CRITICAL_FRACTION) warnings.push({ kind: "contextCritical", params: { percent: Math.round(context.fraction * 100) } });
  else if (context.source === "reported" && context.fraction !== undefined && context.fraction >= WARN_FRACTION) warnings.push({ kind: "contextHigh", params: { percent: Math.round(context.fraction * 100) } });
  const fileList = [...files.values()].sort((a, b) => b.reads + b.edits - (a.reads + a.edits) || a.path.localeCompare(b.path));
  // Repeats: the same reader reading the same part of a file again and again while neither the file nor the reader's context changed.
  for (const f of fileList) {
    const runs = [...readRuns.values()].filter((r) => r.path === f.path && r.count >= REPEAT_READS && r.chars / r.count >= LARGE_READ_CHARS);
    if (!runs.length) continue;
    const worst = runs.reduce((a, b) => (b.count > a.count ? b : a));
    const who = [...new Set(runs.map((r) => labelOf(r.owner)))];
    const chars = runs.reduce((n, r) => n + r.chars, 0);
    warnings.push({ kind: "repeatedReads", params: { path: f.path, count: worst.count, tokens: estimateTokens(chars), who: who.join(", ") } });
  }
  if (toolCalls > 0 && !totals) warnings.push({ kind: "noUsage", params: {} });

  return {
    files: fileList,
    tools: [...tools.values()].sort((a, b) => b.calls - a.calls || a.name.localeCompare(b.name)),
    turns,
    attachments,
    context,
    compactions,
    totals,
    warnings,
    toolCalls,
  };
}
