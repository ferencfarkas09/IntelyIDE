// The wire types of Loops: what `loops_*` commands send and receive (`crates/loops`, `crates/loops_host`). Hand-written like the other
// modules' types; `loops.contract.test.ts` checks them against the loop files of `crates/loops/tests/fixtures`.

export type ApprovalMode = "readOnly" | "ask" | "edit" | "automatic" | "bypass";
/** What a loop file may ask for (a loop never uses Bypass). */
export type LoopMode = Exclude<ApprovalMode, "bypass">;

export type Place = { kind: "local" } | { kind: "server"; id: string } | { kind: "sandbox" };

export interface AgentSpec {
  type: "agent";
  prompt: string;
  role: string;
  provider: string;
  model: string;
  place: Place;
  approval?: ApprovalMode | null;
  timeoutSecs: number;
  tokenBudget: number;
  writes: string[];
}
export interface EnvBinding {
  name: string;
  value: string;
}
export interface ScriptSpec {
  type: "script";
  argv: string[];
  stdin?: string | null;
  env: EnvBinding[];
  timeoutSecs: number;
  writes: string[];
}
export interface GateSpec {
  type: "humanGate";
  message: string;
}
export interface JoinSpec {
  type: "join";
  mode: "all" | "any";
}
export interface DeliverSpec {
  type: "deliver";
  title: string;
  from: string;
}
export type NodeSpec = AgentSpec | ScriptSpec | GateSpec | JoinSpec | DeliverSpec;
export type NodeType = NodeSpec["type"];

export interface Node {
  id: string;
  title: string;
  layout: { x: number; y: number };
  spec: NodeSpec;
}

export type EdgeKind = "success" | "failure" | "always" | "approved" | "rejected" | "return";
export interface Edge {
  id: string;
  from: string;
  to: string;
  kind: EdgeKind;
  maxAttempts?: number | null;
}
export interface InputDef {
  id: string;
  label: string;
  required: boolean;
  default?: string | null;
  maxChars: number;
}
export interface RunBudget {
  maxTokens: number | null;
  maxSeconds: number | null;
}
export interface LoopDef {
  schema: 1;
  id: string;
  name: string;
  description: string;
  inputs: InputDef[];
  approval: LoopMode;
  budget: RunBudget;
  nodes: Node[];
  edges: Edge[];
}

// ---- validation -------------------------------------------------------------------------------------------------------------

/** One issue of `loops_validate`: the engine's own `code` and fields, its sentence, and the steps and edges it points at. */
export interface IssueView {
  issue: { code: string; [field: string]: unknown };
  message: string;
  nodeIds: string[];
  edgeIds: string[];
  severity: "error" | "warning";
}
export interface Stage {
  index: number;
  nodes: string[];
}
export interface ReportView {
  errors: IssueView[];
  warnings: IssueView[];
  ok: boolean;
  stages: Stage[] | null;
}

// ---- import review ----------------------------------------------------------------------------------------------------------

export type ReviewFlag =
  | { flag: "runsScripts"; nodes: string[] }
  | { flag: "usesServer"; id: string; nodes: string[] }
  | { flag: "automaticApproval"; nodes: string[] }
  | { flag: "shellInline"; nodes: string[] };
export interface LoopSummary {
  id: string;
  name: string;
  description: string;
  approval: ApprovalMode;
  budget: RunBudget;
  agents: { node: string; role: string; provider: string; model: string; place: Place; approval: ApprovalMode; tokenBudget: number; timeoutSecs: number }[];
  scripts: { node: string; program: string; argv: string[]; timeoutSecs: number }[];
  gates: number;
  joins: number;
  delivers: number;
  inputs: string[];
  maxReturns: number;
  stages: Stage[];
  flags: ReviewFlag[];
}
export interface ReviewView {
  parseError: string | null;
  report: ReportView;
  summary: LoopSummary | null;
  def: LoopDef | null;
  canSave: boolean;
}

export interface LibraryList {
  loops: { id: string; name: string; description: string; nodes: number }[];
  broken: string[];
}

// ---- runs -------------------------------------------------------------------------------------------------------------------

export type NodeStatus = "idle" | "ready" | "running" | "waitingGate" | "waitingDeliver" | "succeeded" | "failed" | "skipped";
export type Outcome = "success" | "failure" | "approved" | "rejected";
export type FailReason = "unhandled" | "rejected" | "budgetTokens" | "budgetTime" | "deliverDeclined" | "nothingToDeliver";
export type RunStatus = { state: "running" } | { state: "paused" } | { state: "done" } | { state: "failed"; node: string | null; reason: FailReason } | { state: "cancelled" };

export interface DeliverableMeta {
  version: number;
  hash: string;
  bytes: number;
  summary: string;
  createdMs: number;
}
export interface NodeState {
  status: NodeStatus;
  attempts: number;
  lastOutcome: Outcome | null;
  versions: DeliverableMeta[];
  tokens: number;
  durationMs: number;
  feedback: { from: string; text: string } | null;
  error: string | null;
  note: string | null;
}
export interface RunEvent {
  seq: number;
  atMs: number;
  node: string | null;
  what: string;
}
export interface DeliverRequest {
  requestId: string;
  runId: string;
  nodeId: string;
  title: string;
  fromStep: string;
  version: number;
  contentHash: string;
  summary: string;
  createdMs: number;
}
export interface RunState {
  schema: number;
  runId: string;
  loopId: string;
  inputs: Record<string, string>;
  userMode: ApprovalMode;
  runMode: ApprovalMode;
  status: RunStatus;
  budget: RunBudget;
  tokensUsed: number;
  elapsedMs: number;
  startedMs: number;
  updatedMs: number;
  nodes: Record<string, NodeState>;
  edges: Record<string, "arrived" | "dead">;
  /** Return edge id to the rounds already taken. */
  returns: Record<string, number>;
  pendingDeliver: DeliverRequest | null;
  delivering: string | null;
  events: RunEvent[];
}
export interface RunRow {
  runId: string;
  loopId: string;
  name: string;
  repoId: string;
  status: RunStatus;
  startedMs: number;
  updatedMs: number;
  tokensUsed: number;
  elapsedMs: number;
  driving: boolean;
}
export interface GateItem {
  kind: "gate";
  requestId: string;
  runId: string;
  nodeId: string;
  message: string;
  steps: { nodeId: string; version: number; hash: string; summary: string }[];
}
export interface ScriptItem {
  kind: "script";
  hash: string;
  runId: string;
  nodeId: string;
  argv: string[];
  stdin: string | null;
  /** Every variable the process gets from the loop: name and value, in order. */
  env: [string, string][];
  timeoutSecs: number;
  mode: ApprovalMode;
  /** What the step declares it writes: a declaration, not enforced by the IDE. */
  writes: string[];
  attempt: number;
}
export type InboxItem = GateItem | ScriptItem;

export interface DeliveryResult {
  branch: string;
  commit: string;
  /** Credentials removed. */
  remoteUrl: string;
  remoteUrls?: string[];
  compareUrl: string | null;
}
export interface RunView {
  state: RunState;
  def: LoopDef;
  meta: { repoId: string; repoPath: string; loopId: string; name: string };
  driving: boolean;
  error: string | null;
  delivery: DeliveryResult | null;
  needsYou: InboxItem[];
}

export interface ScriptTrustItem {
  nodeId: string;
  argv: string[];
  stdin: string | null;
  /** Name and value as written in the loop (a value with `{{...}}` is trusted as that template). */
  env: { name: string; value: string }[];
  timeoutSecs: number;
  mode: ApprovalMode;
  /** A declaration the IDE does not enforce. */
  writes: string[];
  /** The files the command starts (inside the repository) with the hash of their content. */
  files: { path: string; sha256: string }[];
  hash: string;
  firstTime: boolean;
}

export interface DeliverPlan {
  repoId: string;
  remote: string;
  /** The first push URL, credentials removed. */
  remoteUrl: string;
  /** EVERY push URL (`git push` goes to all of them), credentials removed. */
  remoteUrls: string[];
  sourceBranch: string;
  targetBranch: string;
  currentBranch: string | null;
  defaultBranch: string | null;
  needsProtectedConfirm: boolean;
  message: string;
  files: { path: string; status: "A" | "M" | "D" }[];
  /** Left out: the commit guard's, and tracked secret-named files that were not ticked. */
  blocked: string[];
  /** Changed tracked files with a secret-looking name: included only when ticked. */
  sensitive: string[];
  signedOffBy: string;
  /** The commit is not signed (`commit.gpgsign` is not used). */
  unsigned: boolean;
  /** Only the `pre-push` hook runs. */
  hooksSkipped: boolean;
  diffstat: { files: number; insertions: number; deletions: number };
  planHash: string;
}

/** The error a command rejects with (`code` is the loops code or the IDE's). `detail` holds the trust list of `needsTrust`. */
export interface LoopsError {
  code: string;
  message: string;
  detail?: string;
}

/** What `git ls-remote` shows about an interrupted delivery (read only). */
export interface RemoteCheck {
  remote: string;
  targetBranch: string;
  remoteCommit: string | null;
  localCommit: string;
  delivered: boolean;
}
