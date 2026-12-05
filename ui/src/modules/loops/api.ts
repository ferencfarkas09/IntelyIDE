// Backend of the Loops window: the `loops_*` commands in the app, an in-memory demo in a plain browser (`?loops=demo|empty`) so the
// screens can be shown and tested. Tests install their own with `setLoopsApi`.
import { call, subscribe } from "../../ipc/rpc";
import { inTauri } from "../l10n/api";
import { createMockLoops } from "./mock";
import type { ApprovalMode, DeliverPlan, DeliveryResult, InboxItem, LibraryList, LoopDef, RemoteCheck, ReportView, ReviewView, RunRow, RunView, ScriptTrustItem } from "./types";

export interface LoopsApi {
  templates(): Promise<LoopDef[]>;
  list(): Promise<LibraryList>;
  load(id: string): Promise<LoopDef>;
  /** Every issue with the steps and edges it points at, and the derived stages. */
  validate(def: LoopDef): Promise<ReportView>;
  save(def: LoopDef, overwrite: boolean): Promise<void>;
  remove(id: string): Promise<void>;
  importReview(text: string): Promise<ReviewView>;
  /** What must be confirmed before `def` runs in this repository (the identity covers the files its commands start). */
  needsTrust(def: LoopDef, repoId: string): Promise<ScriptTrustItem[]>;
  /** The user's own approval setting (what a loop can only narrow). */
  userMode(): Promise<ApprovalMode>;
  /** Rejects with `needsTrust` (the list in `detail`) until the scripts were confirmed: `confirmed` are `[stepId, hash]` pairs. */
  start(def: LoopDef, inputs: Record<string, string>, repoId: string, confirmed: [string, string][]): Promise<string>;
  runs(): Promise<RunRow[]>;
  run(runId: string): Promise<RunView>;
  deliverable(runId: string, step: string, version: number): Promise<string>;
  inbox(): Promise<InboxItem[]>;
  pause(runId: string): Promise<void>;
  resume(runId: string): Promise<void>;
  cancel(runId: string): Promise<void>;
  rerunFrom(runId: string, node: string): Promise<void>;
  answerGate(requestId: string, approve: boolean, note?: string): Promise<void>;
  answerScript(hash: string, allow: boolean): Promise<void>;
  /** `confirmSensitive`: the tracked secret-named files the person ticked (they are left out otherwise). */
  deliverPlan(runId: string, target?: string, confirmSensitive?: string[]): Promise<DeliverPlan>;
  /** The person's click in the confirmation dialog. `confirmProtected` is the exact target branch, when it is protected. Rejects with
   * `deliverInterrupted` when the push failed or timed out: the run stays in `delivering` and the person decides. */
  deliver(runId: string, planHash: string, target: string | undefined, confirmProtected: string | undefined, confirmSensitive?: string[]): Promise<DeliveryResult>;
  /** Read only: what the remote has on the target branch of an interrupted delivery. */
  deliveryCheck(runId: string): Promise<RemoteCheck>;
  resolveDelivery(runId: string, decision: "delivered" | "notDelivered" | "declined", reference?: string): Promise<void>;
  /** A run changed (its id), or only the inbox did (`""`). */
  onChanged(cb: (runId: string) => void): () => void;
}

const tauriApi: LoopsApi = {
  templates: () => call("loops_templates"),
  list: () => call("loops_list"),
  load: (id) => call("loops_load", { id }),
  validate: (def) => call("loops_validate", { def }),
  save: (def, overwrite) => call("loops_save", { def, overwrite }),
  remove: (id) => call("loops_delete", { id }),
  importReview: (text) => call("loops_import_review", { text }),
  needsTrust: (def, repoId) => call("loops_needs_trust", { def, repoId }),
  userMode: () => call("loops_user_mode"),
  start: (def, inputs, repoId, confirmed) => call("loops_start", { def, inputs, repoId, confirmed }),
  runs: () => call("loops_runs"),
  run: (runId) => call("loops_run", { runId }),
  deliverable: (runId, step, version) => call("loops_deliverable", { runId, step, version }),
  inbox: () => call("loops_inbox"),
  pause: (runId) => call("loops_pause", { runId }),
  resume: (runId) => call("loops_resume", { runId }),
  cancel: (runId) => call("loops_cancel", { runId }),
  rerunFrom: (runId, node) => call("loops_rerun_from", { runId, node }),
  answerGate: (requestId, approve, note) => call("loops_answer_gate", { requestId, approve, note }),
  answerScript: (hash, allow) => call("loops_answer_script", { hash, allow }),
  deliverPlan: (runId, target, confirmSensitive) => call("loops_deliver_plan", { runId, targetBranch: target, confirmSensitive }),
  deliver: (runId, planHash, target, confirmProtected, confirmSensitive) => call("loops_deliver", { runId, planHash, targetBranch: target, confirmProtected, confirmSensitive }),
  deliveryCheck: (runId) => call("loops_delivery_check", { runId }),
  resolveDelivery: (runId, decision, reference) => call("loops_resolve_delivery", { runId, decision: decision === "delivered" ? { decision, reference: reference ?? "" } : { decision } }),
  onChanged: (cb) => subscribe<string>("loops:changed", cb),
};

let override: LoopsApi | undefined;
export const setLoopsApi = (api: LoopsApi | undefined): void => void (override = api);

let mock: LoopsApi | undefined;
export function loopsApi(): LoopsApi {
  if (override) return override;
  if (inTauri()) return tauriApi;
  const wanted = new URLSearchParams(globalThis.location?.search).get("loops");
  return (mock ??= createMockLoops(wanted === "empty" ? "empty" : wanted === "cards" ? "cards" : "demo"));
}
