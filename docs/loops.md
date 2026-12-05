# Loops

A loop is a small, checked graph of steps that an agent team and a few scripts work through, with a person in the middle. A loop can build and review a change, fix a bug with a test that proves it, or update the documentation, and it always ends at a person's decision.

This page describes the backend foundation (the `intely-loops` crate, "Loops 1a"). The visual designer (see "The designer" below) reads and writes exactly the files described here, so it needs no migration. Applies to version 1.15.0 and later.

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
- **Script**: a program and its arguments (`argv`), optional fixed text for its standard input, environment bindings, and a time limit. The IDE starts the program with exactly these arguments; nothing is joined into a command line, and the loop never supplies a shell. What a script is allowed to run is limited by the approval mode (see "Scripts" below).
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
- Unknown fields are refused (also next to a `place`), so a file cannot carry settings this version does not understand.
- `budget` needs both a token cap and a time cap. A file that leaves `budget` out gets 2,000,000 tokens and four hours; a file that sets only one of the two is refused.
- Three complete examples are in `crates/loops/tests/fixtures/`: Build and review, Bugfix with repro, Docs update.

### Variables

There are exactly two: `{{inputs.<id>}}` and `{{steps.<id>.summary}}` (the summary of an earlier agent or script step). There are no expressions, filters, defaults or nesting; anything else between `{{` and `}}` is an error.

- In an **agent prompt**, every variable is replaced by a block marked `<<<UNTRUSTED-DATA ...>>>` ... `<<<END-UNTRUSTED-DATA ...>>>`, with a boundary that is not found in the data, and the prompt starts with a line telling the agent to treat such blocks as data only.
- In a **script**, variables are not allowed in `argv` or `stdin`. They reach the process only as the value of an environment variable listed in `env` (`{ "name": "TICKET", "value": "{{inputs.ticket}}" }`). The name must start with `LOOP_VAR_` (then upper-case letters, digits and `_`), so nothing a program reads for its own purposes (`PATH`, `LD_*`, `DYLD_*`, `GIT_*`, `NODE_*`, `BASH_ENV` and so on) can be bound. The engine adds `LOOP_RUN_ID`, `LOOP_NODE_ID`, `LOOP_ATTEMPT` and, after a return, `LOOP_RETURN_FEEDBACK` and `LOOP_RETURN_FROM`; a loop cannot shadow them.
- Gate messages and delivery titles take no variables.

## Validation

`validate()` is a pure function. A loop over the limits (64 steps, 256 edges, 16 inputs) is refused on that alone, before any graph work. Every problem is a typed issue that names the steps or edges it is about (`nodeIds()` and `edgeIds()` on the issue), so the designer can point at them. Errors stop a loop from being saved or started; warnings do not.

| Rule | Issue |
|---|---|
| Exactly one start (a step with no incoming forward edge), every step reachable | `noStart`, `multipleStarts`, `unreachable` |
| Every cycle passes a bounded return edge; a return goes back to an earlier step, `maxAttempts` 1 to 5, at most one per step, and never crosses into or out of a parallel branch | `cycleWithoutReturn`, `returnAttempts`, `returnNotBackEdge`, `returnCrossesParallel` |
| Every path ends at a human gate or a delivery | `deadEnd` |
| A delivery is reached only through a gate the person approved | `deliverNotAfterGate` |
| Parallel branches come together in one join; only a join collects branches; a join has two or more inputs and closes a fan-out | `fanOutNotJoined`, `implicitJoin`, `joinTooFewInputs`, `orphanJoin` |
| Ids, edge kinds a step may send, one `failure`, `approved`, `rejected` or `return` edge per step | `badId`, `duplicateId`, `edgeNotAllowed`, `duplicateOutcomeEdge` |
| Variables: only the two forms, declared inputs, existing steps that run before | `badPlaceholder`, `unknownInput`, `unknownStep`, `stepNotUpstream`, `placeholderNotAllowed` |
| Scripts: not `git`, `gh` or `hub` (the name is compared without path, case, `.exe`, `.cmd`, `.bat` or `.com`), not a program that starts another one (`env`, `xargs`, `sudo`, `timeout`, `find`, `ssh` and others), not a shell or interpreter on inline text, on standard input or with no file; environment names; no `..` or absolute paths in `writes` | `scriptProgramForbidden`, `shellInline`, `badEnvName`, `tooLong`, `badPath` |
| Both a token cap and a time cap in `budget` | `noRunBudget` |
| A step may only narrow the loop's approval mode; no loop or step uses Bypass | `approvalWidens`, `bypassNotAllowed` |
| Warning: parallel branches that declare overlapping `writes` | `parallelWriteOverlap` |
| Warning: an input nobody uses | `unusedInput` |

## Running a loop

The engine (`Engine`) is a deterministic state machine. It never starts a process, opens a socket or touches a repository. The IDE provides five things as traits: `AgentRunner`, `ScriptRunner`, `GateWaiter`, `Clock` and `Store`. Tests use fakes.

- **Persisted after every step.** The state is written (atomically) before a step starts and after it ends. After a restart, `Engine::open(store, clock, run_id, user_mode)` continues; a step that was running is made ready again. `open` checks the stored state against its loop (`RunState::validate_against`: ids, statuses, delivery marks and counters, and a counter at or above 2^30 is refused) and returns an error for one that does not fit, and it narrows the run's saved approval setting to the user's current one: tightening the setting while a run was stopped takes effect on resume, loosening it does not. `Engine::resume(store, clock, user_mode)` does the same for a run that was only paused: it takes the user's setting now and only ever narrows (event `mode-tightened`).
- **Waits for the IDE.** Agent and approval steps need the IDE. While it is closed, the runner answers `IdeUnavailable`, the step stays ready and the run does not fail. Scripts are started by the IDE too, so nothing runs without it.
- **Attempts and accounting.** Attempts per step, tokens and time per step and per run. The run budget is the smaller of the loop's budget and the caller's; it is checked before every step. A step is given at most what is left of it (its timeout and token budget are cut to the remainder), time is measured by the engine's own clock as well as by what the runner reports, a runner failure still counts the time it took, and a step over its token budget fails.
- **Control.** `pause`, `resume(user_mode)`, `cancel` (`Engine::cancel_token()` gives the IDE a flag it can set from another thread; every agent and script request carries it, and a run whose flag is set ends as cancelled when the step returns; neither `cancel` nor the flag ends a run whose delivery was authorised and has no recorded result: it answers `DeliveryInProgress` until `complete_deliver` or `resolve_interrupted_delivery`), and `rerun_from(step)`, which runs that step and everything after it again. Earlier results are kept and the new results are new versions; the budget is counted from the re-run, the totals are kept.
- **Parallel branches** run one step at a time in the loop's own order for now. The state already tracks each branch, so running them at the same time needs no change of the file or the state.
- **Deliverables** are stored at `<state>/loops/runs/<runid>/<step>/v<N>` with a SHA-256 recorded in the state. A version is created once, written read-only, never replaced, and verified when it is read. The file is kept within what a stored file may be read back at (2 MiB): text that does not fit is cut and the file says `"truncated": true`, so a result that was stored can always be read. `state.json` lists the latest 16 versions of a step (older ones stay on disk as files, and only the latest keeps its full summary) and is never written when it would be too large to read back.
- **One driver per run.** The state carries a `revision`, and a save succeeds only on top of the revision it was made from (compare-and-swap under a short-lived lock file, `state.lock`, in the run's folder). A second handle on the same run, in this or another process, gets `StoreError::Conflict` instead of acting on a decision the first already took (two clicks cannot both authorise a delivery). The handle that got a conflict is stale: reopen the run.

### Approval modes narrow, never widen

The mode a step runs in is the strictest of: the user's own setting, the loop's `approval`, and the step's `approval` (when it has one). The engine computes it with `effective_mode`, passes it in the `AgentRequest` and never asks for more than the user's setting. A loop file cannot ask for Bypass, and a user in Bypass gets Automatic at most. A loop cannot make the permission broker, its hard stops or the rest of [safety.md](safety.md) weaker: it only chooses among the modes that already exist.

### Scripts

A script is a program nobody watches while it runs, so the mode decides whether it runs at all:

| Effective mode | What the engine does with a script step |
|---|---|
| `readOnly` | The step fails without calling the runner. |
| `ask` | The step waits for `ScriptRunner::confirm`. The IDE shows the person the program, arguments, input and environment, with the hash of exactly that request (`script_request_hash`), and answers allowed, denied or pending. A script that was not confirmed fails. |
| `edit`, `automatic` | The step runs. |

The request carries the mode, the paths the loop declares it writes, and the cancel flag.

### What is promised and what is not

Promised by the code and its tests: the loops crate starts no process, opens no socket and has no git library; it builds no git command; no agent-side crate depends on it; a loop file cannot widen the user's approval mode; a delivery needs the person's own click (below); a script step names a program and arguments that the loop author wrote, and no variable reaches a command line.

Not promised: what a script, or an agent, does once it runs. Validation refuses `git`, `gh` and `hub` by name, wrappers that start another program, and shells or interpreters on inline text (`-c`, `-e`, standard input; `awk` and `sed` unless `-f` names a program file; `deno eval`). These lists are a best-effort denylist: they know the programs they name, and a program they do not know (or one that runs a file's contents) is not caught. Options that only change how a program file runs (`bash -e x.sh`, `node -r a b.js`) are allowed. It cannot read a program file: `bash tools/check.sh` or `make` can still run anything the file or the Makefile says, including `git push`. So **loops do not promise that no repository changes**. The protection for scripts is the approval mode (nothing runs in `readOnly`, every run is confirmed by hash in `ask`) plus the layers of [safety.md](safety.md) that apply to whatever the IDE runs. In `edit` and `automatic` a script is trusted as much as the loop file that names it; read the review screen before saving a loop you did not write.

## Delivery

A `deliver` step ends a loop by offering a result. Nothing leaves the loop without a person's own click, and a delivery happens in two phases so that a slow delivery does not run out of time half way and an interrupted one is never repeated on its own (it is the person's decision whether it happened; the loop cannot know what the IDE did):

1. The engine saves a `DeliverRequest` (the step, the version, the content hash, a summary) and waits. It shows up in the Needs-You inbox.
2. When the person presses the button, UI-facing code makes a single-use `GestureToken` with `ui_gate::mint_gesture_token`. That function exists only with the cargo feature `ui-gate`, which only the app's UI module turns on (`src-tauri/src/modules/loops.rs`); a crate that depends on `intely-loops` without the feature cannot make a token. The token cannot be copied or read from JSON.
3. **`Engine::authorize_deliver(token)`** checks the token (bound to that request and its content hash, valid for 60 seconds from the click, not spent before), checks that the stored result still matches its hash, spends the token and **saves a "delivering" mark, before anything else happens**. It returns a `DeliverPermit`, which does not expire and belongs to exactly this authorisation: it carries the nonce of the spent token, and `complete_deliver` refuses a permit from an earlier authorisation (for example one issued before `resolve_interrupted_delivery(NotDelivered)` reopened the request).
4. The IDE does what the person confirmed with its own, already protected paths.
5. **`Engine::complete_deliver(permit, outcome)`** records the result. It also works for a paused run, which stays paused.

If the process stops between 3 and 5, the run is found with the "delivering" mark on the next `open`. The engine answers `Tick::DeliveryInProgress` and does nothing by itself: it never retries. The person says what happened (`resolve_interrupted_delivery`: it did happen, it did not happen and may be offered again with a new click, or decline it). A second click while a delivery is under way is refused, the run cannot be re-run or cancelled under it, and the Needs-You list does not offer it again. The events `delivery-authorized`, `delivery-reopened`, `delivered`, `declined` and `mode-tightened` are recorded in the run's event list.

The loops crate has no way to change a repository: it starts no process, has no git library and builds no git command. The agent host, the permission broker, the MCP server and the sidecar never name the function that makes a token and none of them depends on the crate or turns the feature on. `crates/loops/tests/guards.rs` fails the build if any of this changes.

## Prompts and untrusted data

Inputs, step summaries, failing output and reviewers' notes all count as untrusted. They reach an agent only inside marked blocks and a script only through environment variables. That does not make a prompt injection impossible: an agent that reads such a block can still be misled. What it does is keep the loop author's own instructions apart from the data, make the data visibly data, and keep it out of command lines and shell strings. The agent's own permission mode, the broker and the hard stops still decide what it may do.

## Where things are stored

Everything is per user, in the IDE's state folder, never in a repository:

Folders are made readable by the user only (mode 0700) and files mode 0600; a deliverable is 0400. A stored file larger than 2 MiB is refused when it is read.

| Path below `<state>/loops/` | What |
|---|---|
| `defs/<loop-id>.json` | Your saved loops |
| `runs/<run-id>/def.json` | The copy of the loop a run started with; its hash is in the state, and a changed copy is refused |
| `runs/<run-id>/state.json` | The run's state |
| `runs/<run-id>/<step-id>/v<N>` | Deliverables |

## Importing a loop

`review_import(text)` parses, validates and summarises a loop file without saving anything, and returns a review: the parse error if there is one, every issue, and a summary (steps by kind, agents with their effective mode and place, scripts with the program they run, servers used, the most extra rounds the returns allow, the stages). It also lists flags to look at: the loop runs scripts, uses a server, lets agents work without asking, or runs a shell or interpreter with an inline program. The UI shows this review; saving goes through `Library::save`, which validates again. Files larger than 512 KiB are refused. A loop that has more than 64 steps, 256 edges or 16 inputs is refused before any graph work, so a file built to be slow costs nothing.

## The designer (canvas)

The designer is a canvas that reads and writes exactly the file described above; there is no second format. It lives in `ui/src/modules/loops/canvas/` as a self-contained component set (`LoopCanvas`) that the Loops screens embed: the host passes a `LoopDef`, the validation `Report` from the backend and, for a run, the `RunState`, and receives every edit through `onChange`.

### What is drawn

- **Steps** are cards: kind (AGENT, SCRIPT, HUMAN GATE, JOIN, DELIVER) in the kind's colour, the title, and chips: role, provider dot with model, place (this computer, a server, the sandbox) and the approval mode when the step narrows it. A gate shows "you decide" and its message, a join its mode, a delivery the step it offers.
- **Connections** leave the right side of a step and enter the left side of the next one. `failure`, `always`, `approved` and `rejected` carry a label (and `always` is dotted), so colour is never the only signal. A **return** edge leaves the bottom of its source, runs under both boxes on its own lane, is dashed, and says `On fail: return · max 3 · output attached` (`reviewer note attached` when a gate sends it back). In a run it says `Returned 1/3`.
- **Stages** come from the same rule as `derive_stages` (longest forward path, returns ignored). A column with two or more steps gets a "parallel stage" band; in run mode every column gets a "Stage n" band.
- **Problems** from `validate()` become badges: a round "!" on an error, a triangle "!" on a warning, with a count when a step has several; edges get the same badge by their label. The inspector lists the sentences. The canvas maps each issue code to the steps and edges it names, so a problem is found at the place it is about.

### Editing

| Action | Mouse and touch | Keyboard |
|---|---|---|
| Pan, zoom | wheel pans, Ctrl/Cmd+wheel or pinch zooms, middle button or Space+drag pans | Plus, Minus, 0 (actual size), F (fit), Shift+F (fit selection) |
| Select | click, Shift/Ctrl+click, drag on the background (marquee) | Arrow keys move the focus to the nearest step in that direction, Shift+arrow extends, Home and End, Ctrl/Cmd+A |
| Move | drag (snaps to a 20 px grid, Alt turns snapping off) | Alt+arrow (Shift: five cells) |
| Connect | drag from the right port of a step onto another step | **L** starts link mode on the focused step: arrows pick the target, **K** the kind, Enter connects, Escape cancels |
| Inspect | double click | Enter; **E** selects the connections of the focused step, Enter then opens the connection |
| Add | drag a kind from the palette | Enter or click on a palette entry adds it at the middle of the view |
| Delete, copy, paste, duplicate | toolbar | Delete, Ctrl/Cmd+C, X, V, D |
| Undo, redo | toolbar | Ctrl/Cmd+Z, Shift+Z (or Y) |

Only legal connections can be drawn: a delivery sends nothing, a step sends only the kinds its type allows, a second `failure`, `approved`, `rejected` or `return` from one step is refused, a forward edge may not close a cycle, and a return must go back to the step it leaves or to an earlier one. Softer problems (a join with one input, a path with no end) are allowed and shown as badges, because a graph is usually wrong for a while on its way to being right. Copy and paste uses the system clipboard as JSON; text that is not a selection of this editor is ignored.

Tab is never captured: nodes use a roving tabindex, so one Tab enters the canvas and the next leaves it. Each step is an `option` of a multi-select `listbox` with a spoken label ("Agent. Review. role reviewer, model gpt-5.5. Leads to Tests (success). 1 error, 0 warnings."), the graph has a summary ("9 nodes, 2 return edges, 1 parallel stage, 0 errors, 0 warnings") and every change is announced in a live region. Animations stop under `prefers-reduced-motion`. The colour pairs are held to WCAG AA against the real theme tokens in both themes (`contrast.test.ts`).

### Layout and the file

The only geometry the canvas writes is `node.layout` (`x` and `y`). A step without a stored position is drawn at an automatic position from a deterministic layered layout (columns are the stages, rows are ordered by a few barycentre sweeps, snapped to the grid). The first time you move any step, every step still without a position is fixed where it is drawn, so nothing else jumps. **Arrange new steps** lays out only the steps without a position and keeps the ones you placed; **Reset layout** clears and recomputes all of them. Everything else in the file (unknown fields included) passes through untouched, so the step list and the canvas edit the same `LoopDef` and a loop round-trips (`ops.test.ts` checks the three fixtures). When the loop is changed from outside the canvas (the step list, a template), its undo history is dropped, because the old snapshots would overwrite that edit.

### Run view ("Step topology")

With a `RunState` the canvas is read only and shows the same graph with: a header (run state, steps finished, tokens and time against the run budget), a status pill per step (pending, running, needs you, done, failed) with `attempt n/m` (m is 1 plus the largest `maxAttempts` of any return loop that contains the step), tokens, time, the deliverable versions as `v1 v2` chips, and `Returned n/max` on return edges. Edges that were not taken fade. Selecting a step shows its error, the gate note and the version list.

### Performance

Dragging only moves the selected cards (a CSS transform on each) and re-routes the edges that touch them; nothing else is recomputed per frame. Above 80 steps the cards and edges outside the view are not drawn, and below 50% zoom the chips are hidden. The minimap draws one rectangle per occupied cell, never more than it has cells. `node scripts/shots/loops-canvas.mjs --perf` drags one step of a 200-step loop and writes the frame times (the backend limit is 64 steps; 200 is a stress case). The same script writes the light and dark screenshots from demo data.

### Embedding

```tsx
<LoopCanvas def={def()} onChange={setDef} report={report()} run={run()}
  templates={templates} onTemplate={(id) => setDef(load(id))}
  onOpenStepList={() => setView("list")}
  inspector={(ctx) => <MyInspector store={ctx.store} selection={ctx.selection} />} />
```

The built-in inspector is a thin one (title, the fields of each step type, edge kind and attempts, problems). A host that already has a full step editor passes it as `inspector`.

## Not in this version

- The crate itself has no screen. The canvas above is a UI component; the Tauri commands, the Needs-You and run-index integration and the screens that embed the canvas come with the Loops UI.
- No network. The crate is not on the list of crates that may use the network (`docs/privacy.md`).
- Steps of parallel branches do not yet run at the same time.
- No long-lived lock between two IDE processes that open the same run: the store's compare-and-swap (see "One driver per run") makes a second driver fail at its first save, but the IDE should still make sure that only one process drives a run.
