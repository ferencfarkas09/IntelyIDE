# Loops

A loop is a small, checked graph of steps that an agent team and a few scripts work through, with a person in the middle. A loop can build and review a change, fix a bug with a test that proves it, or update the documentation, and it always ends at a person's decision.

This page describes the backend foundation (the `intely-loops` crate, "Loops 1a"). There is no canvas yet: the visual designer comes later and will read and write exactly the files described here, so it needs no migration. Applies to version 1.15.0 and later.

## Concepts

| Word | Meaning |
|---|---|
| Loop | One definition: inputs, steps (nodes), connections (edges), an approval mode and a budget. Stored as one JSON file, `schema: 1`. |
| Step | A node. Five kinds: **agent**, **script**, **human gate**, **join**, **deliver**. |
| Edge | A connection that is followed on an outcome: `success`, `failure`, `always`, `approved`, `rejected`, or the bounded back-edge `return`. |
| Run | One execution of a loop. It has its own copy of the loop, its own state file and its own results. |
| Deliverable | The result of a step, stored once and never changed. A step that runs again makes the next version. |
| Stage | A column in the run view: steps grouped by how far they are from the start. Derived from the graph, never stored. |

### The five steps

- **Agent**: a prompt template, a role, a provider and model, a place to run (`local`, a managed `server` by id, or a `sandbox`), an optional approval mode, a time limit and a token budget.
- **Script**: a program and its arguments (`argv`), optional fixed text for its standard input, environment bindings, and a time limit. The program is started with exactly these arguments; nothing is joined into a command line, and no shell is chosen for it.
- **Human gate**: shows a message and the results so far, and waits for Approve or Reject. It uses the Needs-You inbox: the IDE's `GateWaiter` puts the question there and reports the answer.
- **Join**: collects parallel branches. `all` waits for every branch, `any` goes on with the first one that succeeded.
- **Deliver**: offers the latest result of a named step. It never changes anything by itself (see "Delivery" below).

### Edges and returns

`success` and `failure` follow a script or agent; `approved` and `rejected` follow a gate; `always` follows any outcome. Several edges of the same kind from one step start parallel branches, which must come together in a join.

A **return** edge goes back to the step it leaves or to an earlier one. It is taken when its source fails (or a gate rejects) and attempts are left, `maxAttempts` from 1 to 5 per run. The target and everything after it start over, and the target receives the failing output or the reviewer's note. That text is untrusted data (see below). When the attempts are used up, the `failure` or `rejected` edge applies, and without one the run stops as failed. Every cycle has to pass a return edge, so a loop always ends.

## File format

```json
{
  "schema": 1,
  "id": "build-and-review",
  "name": "Build and review",
  "description": "...",
  "inputs": [{ "id": "task", "label": "What should be built?", "required": true, "maxChars": 4000 }],
  "approval": "edit",
  "budget": { "maxTokens": 600000, "maxSeconds": 5400 },
  "nodes": [
    { "id": "build", "title": "Build", "layout": { "x": 0, "y": 0 },
      "spec": { "type": "agent", "prompt": "Implement: {{inputs.task}}", "role": "coder", "provider": "claude",
                "model": "claude-sonnet-5-5", "place": { "kind": "local" }, "timeoutSecs": 900,
                "tokenBudget": 200000, "writes": ["src"] } },
    { "id": "tests", "layout": { "x": 260, "y": 0 },
      "spec": { "type": "script", "argv": ["cargo", "test"], "timeoutSecs": 900 } }
  ],
  "edges": [
    { "id": "e1", "from": "build", "to": "tests", "kind": "success" },
    { "id": "r1", "from": "tests", "to": "build", "kind": "return", "maxAttempts": 3 }
  ]
}
```

- Ids of loops, steps, edges and inputs are `[a-z0-9-]{1,32}`.
- `layout` holds only where the designer drew the box. Validation, stages and the engine never read it, so moving a box never changes what a loop does.
- Unknown fields are refused, so a file cannot carry settings this version does not understand.
- Three complete examples are in `crates/loops/tests/fixtures/`: Build and review, Bugfix with repro, Docs update.

### Variables

There are exactly two: `{{inputs.<id>}}` and `{{steps.<id>.summary}}` (the summary of an earlier agent or script step). There are no expressions, filters, defaults or nesting; anything else between `{{` and `}}` is an error.

- In an **agent prompt**, every variable is replaced by a block marked `<<<UNTRUSTED-DATA ...>>>` ... `<<<END-UNTRUSTED-DATA ...>>>`, with a boundary that is not found in the data, and the prompt starts with a line telling the agent to treat such blocks as data only.
- In a **script**, variables are not allowed in `argv` or `stdin`. They reach the process only as the value of an environment variable listed in `env` (`{ "name": "TICKET", "value": "{{inputs.ticket}}" }`). The engine adds `LOOP_RUN_ID`, `LOOP_NODE_ID`, `LOOP_ATTEMPT` and, after a return, `LOOP_RETURN_FEEDBACK` and `LOOP_RETURN_FROM`. Names that change how a process loads code, finds programs or talks to git (`PATH`, `LD_*`, `DYLD_*`, `GIT_*`, `NODE_*`, `BASH_ENV` and others) cannot be bound.
- Gate messages and delivery titles take no variables.

## Validation

`validate()` is a pure function. Every problem is a typed issue that names the steps or edges it is about (`nodeIds()` and `edgeIds()` on the issue), so the designer can point at them. Errors stop a loop from being saved or started; warnings do not.

| Rule | Issue |
|---|---|
| Exactly one start (a step with no incoming forward edge), every step reachable | `noStart`, `multipleStarts`, `unreachable` |
| Every cycle passes a bounded return edge; a return goes back to an earlier step, `maxAttempts` 1 to 5, at most one per step, and never crosses into or out of a parallel branch | `cycleWithoutReturn`, `returnAttempts`, `returnNotBackEdge`, `returnCrossesParallel` |
| Every path ends at a human gate or a delivery | `deadEnd` |
| A delivery is reached only through a gate the person approved | `deliverNotAfterGate` |
| Parallel branches come together in one join; only a join collects branches; a join has two or more inputs and closes a fan-out | `fanOutNotJoined`, `implicitJoin`, `joinTooFewInputs`, `orphanJoin` |
| Ids, edge kinds a step may send, one `failure`, `approved`, `rejected` or `return` edge per step | `badId`, `duplicateId`, `edgeNotAllowed`, `duplicateOutcomeEdge` |
| Variables: only the two forms, declared inputs, existing steps that run before | `badPlaceholder`, `unknownInput`, `unknownStep`, `stepNotUpstream`, `placeholderNotAllowed` |
| Scripts never run `git`, `gh` or `hub`; environment names; no `..` or absolute paths in `writes` | `scriptProgramForbidden`, `badEnvName`, `badPath` |
| A step may only narrow the loop's approval mode; no loop or step uses Bypass | `approvalWidens`, `bypassNotAllowed` |
| Warning: parallel branches that declare overlapping `writes` | `parallelWriteOverlap` |
| Warning: a shell with an inline program; an input nobody uses | `shellInline`, `unusedInput` |

## Running a loop

The engine (`Engine`) is a deterministic state machine. It never starts a process, opens a socket or touches a repository. The IDE provides five things as traits: `AgentRunner`, `ScriptRunner`, `GateWaiter`, `Clock` and `Store`. Tests use fakes.

- **Persisted after every step.** The state is written (atomically) before a step starts and after it ends. After a restart, `Engine::open` continues; a step that was running is made ready again.
- **Waits for the IDE.** Agent and approval steps need the IDE. While it is closed, the runner answers `IdeUnavailable`, the step stays ready and the run does not fail. Scripts are started by the IDE too, so nothing runs without it.
- **Attempts and accounting.** Attempts per step, tokens and time per step and per run. The run budget is the smaller of the loop's budget and the caller's; it is checked before every step, and a step over its own token budget fails.
- **Control.** `pause`, `resume`, `cancel`, and `rerun_from(step)`, which runs that step and everything after it again. Earlier results are kept and the new results are new versions; the budget is counted from the re-run, the totals are kept.
- **Parallel branches** run one step at a time in the loop's own order for now. The state already tracks each branch, so running them at the same time needs no change of the file or the state.
- **Deliverables** are stored at `<state>/loops/runs/<runid>/<step>/v<N>` with a SHA-256 recorded in the state. A version is created once, written read-only, never replaced, and verified when it is read.

### Approval modes narrow, never widen

The mode a step runs in is the strictest of: the user's own setting, the loop's `approval`, and the step's `approval` (when it has one). The engine computes it with `effective_mode`, passes it in the `AgentRequest` and never asks for more than the user's setting. A loop file cannot ask for Bypass, and a user in Bypass gets Automatic at most. A loop cannot make the permission broker, its hard stops or the rest of [safety.md](safety.md) weaker: it only chooses among the modes that already exist.

## Delivery

A `deliver` step ends a loop by offering a result. Nothing leaves the loop without a person's own click:

1. The engine saves a `DeliverRequest` (the step, the version, the content hash, a summary) and waits. It shows up in the Needs-You inbox.
2. The UI shows the request. When the person presses the button, UI-facing code makes a single-use `GestureToken` with `ui_gate::mint_gesture_token`. The token cannot be copied or read from JSON, is bound to that request and its content hash, and is valid for 60 seconds.
3. The IDE does what the person confirmed with its own, already protected paths, then calls `Engine::complete_deliver(token, outcome)`. The engine checks the token, checks that the deliverable still matches its hash, and records the result. A used, old or foreign token is refused.

The loops crate has no way to change a repository: it starts no process, has no git library and builds no git command. A script step may not run `git`, `gh` or `hub`. The agent host, the permission broker, the MCP server and the sidecar never name the function that makes a token, and none of them depends on the crate. `crates/loops/tests/guards.rs` fails the build if any of this changes.

## Prompts and untrusted data

Inputs, step summaries, failing output and reviewers' notes all count as untrusted. They reach an agent only inside marked blocks and a script only through environment variables. That does not make a prompt injection impossible: an agent that reads such a block can still be misled. What it does is keep the loop author's own instructions apart from the data, make the data visibly data, and keep it out of command lines and shell strings. The agent's own permission mode, the broker and the hard stops still decide what it may do.

## Where things are stored

Everything is per user, in the IDE's state folder, never in a repository:

| Path below `<state>/loops/` | What |
|---|---|
| `defs/<loop-id>.json` | Your saved loops |
| `runs/<run-id>/def.json` | The copy of the loop a run started with; its hash is in the state, and a changed copy is refused |
| `runs/<run-id>/state.json` | The run's state |
| `runs/<run-id>/<step-id>/v<N>` | Deliverables |

## Importing a loop

`review_import(text)` parses, validates and summarises a loop file without saving anything, and returns a review: the parse error if there is one, every issue, and a summary (steps by kind, agents with their effective mode and place, scripts with the program they run, servers used, the most extra rounds the returns allow, the stages). It also lists flags to look at: the loop runs scripts, uses a server, lets agents work without asking, runs a shell with an inline program, or has no budget. The UI shows this review; saving goes through `Library::save`, which validates again. Files larger than 512 KiB are refused.

## Not in this version

- No canvas and no commands yet: the crate is the foundation. The Tauri commands, the Needs-You and run-index integration and the designer come next.
- No network. The crate is not on the list of crates that may use the network (`docs/privacy.md`).
- Steps of parallel branches do not yet run at the same time.
