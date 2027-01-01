# Design: the plan page (target 1.17)

Status: **implemented in phase 2 (target 1.17), with the owner's decisions below.** The file keeps the design reasoning; where the build differs from the first design the text says so.

Owner decisions (recorded in PR #171):

1. **Part 2 = option B.** Part 1 plus a one-line hint that the person can ask the agent to publish the plan in Ask mode through the agent's own Artifact tool and its normal card. No Publish button and no upload code of our own. Option C (click-minted grant) is a later, separate PR that needs a real-machine check first. See [Part 2](#part-2-publish-as-artifact-feasibility-verdict) and `docs/design-plan-artifacts.md`.
2. **Plan editing by the person is out of 1.17**: comments plus the existing revise (deny with note) flow only.
3. **Diagrams: real Mermaid was evaluated and refused by the repository's own policy gates, so the in-house subset renderer ships.** Evidence in [Diagrams](#renderer-and-sanitizer-decision).

## What exists today (read in the repo)

- Plan mode: the policy treats `ExitPlanMode` as a UI card (`crates/agent_core/src/policy/decide.rs`, rules `other.ui-card`, `other.exit-plan`, `other.exit-plan-delegate`; `EnterPlanMode` is refused, `other.enter-plan`). A sub-agent can never leave plan mode.
- The plan text arrives with the permission request (`ui/src/store/agent-reducer.ts`: `plan` redacted, at most 64 KiB, `planTruncated`). The sidecar falls back to the turn's last assistant text when the CLI sends no plan (`gate.ts`, `lastText`). The plan is therefore already in the run's event log (`runs/<agentId>.jsonl`), and the resolved card keeps it (`PermissionItem.plan`).
- The card (`ui/src/components/chat/PlanApprovalCard.tsx`) shows the plan via `<Markdown>`, a mode picker (never Bypass, Automatic never default), **Approve** and **Request changes**. A revision is `deny` plus the typed note; the gate tells the model "Revise it and call ExitPlanMode again" (`PLAN_REJECT_DEFAULT`). So a **revise flow exists**; the page reuses it.
- Card rules from 1.15 live in `ui/src/components/chat/Cards.tsx` (`guardKeys`, `keyClickTooSoon` = 600 ms key guard, typing guard 1.5 s, `focusRequest` never steals focus from the composer, `MoreBelow`, `refocusAfterAnswer`). Unchanged and reused.
- Renderer: `ui/src/components/chat/mdRender.ts` = `marked` + `DOMPurify` with `ALLOWED_TAGS` (p, br, strong, em, del, code, pre, span, ul, ol, li, blockquote, h1-h6, hr, table family, div), `ALLOWED_ATTR` = class, title, data-lang, start; `ALLOW_DATA_ATTR: false`. No `a`, `img`, `iframe`, `style`, `script`; a link renders as a `<span class="md-link" title=href>`. This is the only HTML path and the plan page keeps it.
- Toggle pattern: `ui/src/modules/versions/{index,toggle}.ts` (localStorage mirror for a synchronous read, durable copy in `settings.json` namespace `extras`).
- Dependencies: `dompurify`, `marked` already in `ui/package.json`. `mermaid` is not.

`CLAUDE.md` / `AGENTS.md` do not exist in this repository; the rules used here come from `docs/safety.md`, `docs/privacy.md`, `docs/design-system.md`, `CONTRIBUTING.md` and the PR template.

## Part 1: a local plan page (default, nothing leaves the machine)

### UX

When an `ExitPlanMode` request arrives (and for any resolved plan card), the transcript shows the compact card as now, plus **Open plan** (also `Cmd/Ctrl+Shift+P` when the card is focused). Opening shows the plan in a tab/pane (`plan:<runId>:<n>`), not a modal, so the composer stays usable.

Layout of the page:

1. Header: title (first `#` heading or "Plan"), run name, time, state chip: Pending, Approved in {mode}, Revision requested or Superseded; size.
2. Outline (left, collapses to a menu on narrow widths): the headings, keyboard navigable.
3. Body: real typographic hierarchy (the design-system scale, 65ch measure, no new fonts); every `##`/`###` section is a collapsible `<details>`-style disclosure (button with `aria-expanded`, all open by default; Expand all / Collapse all). Tables get a horizontal scroller with a focusable region. Code blocks get a copy button (UI-only, local clipboard).
4. **Steps checklist**: a task list (`- [ ]`/`- [x]`, or a numbered list under a heading matching Steps/Plan/Implementation, or the Hungarian equivalents) becomes a checklist. Status follows the run: each step is `todo`, `doing`, `done`, `skipped`. Sources, in this order: the agent's own `TodoWrite` plan entries (`ev.type === "plan"` items already in the reducer, matched to steps by normalised text, then by order if counts match), else nothing (the checklist stays static, never guessed). The person cannot tick a box; status is read-only and derived.
5. Diagrams: see below.
6. Footer actions: Export (.md / .html, via the save dialog), Print, Comment.
7. The approve / request-changes card keeps its place at the bottom of the transcript (and a compact copy sits in the page footer, sharing one state), with all 1.15 rules: never takes focus from the composer, never taller than the visible transcript, 600 ms key guard, 1.5 s typing guard, **Deny/Request changes before Approve in tab order is not changed**: the existing order and the "Deny/Reject first" rule of the other cards are kept as `PlanApprovalCard` has them today (Approve primary, Request changes second, Reject-without-note inside the revise form); the page does not add a new Approve button without the guards.

Light/dark follow the theme tokens (`theme/tokens.css`); `prefers-reduced-motion` removes the disclosure and scroll animation; everything is operable by keyboard (outline with arrow keys, disclosure buttons, skip link to the body, visible focus ring); headings are real `h1-h6`, the outline is a `nav` with `aria-label`.

A setting **Settings > Plan view: Page / Plain card** (`extras.planPage`, default Page; there is no "Chat" section in Settings, so it is a small section of its own) keeps the plain 1.15 card as a fallback. No other toggle.

### Comment and revise

Each section has a **Comment** button. A comment is a local note (section heading path + text), kept in memory and in the run record draft until sent. **Send revision** builds one feedback message ("Revise the plan. Comments by section: ## Steps: ...") capped at 8 KiB and sends it through the existing `deny` + `feedback` path of the card, so the model answers with a new `ExitPlanMode`; that arrives as a new plan version (n+1), the old one is marked Superseded and stays readable. The same answer goes through `keyClickTooSoon`/the typing guard. **Edit** is not offered in 1.17 (owner decision): editing the agent's text locally and sending the text back as "the plan" would let a person-typed block pass as agent output; comments cover the need with the existing flow. "Use comments as a revision" does not send anything: it opens the card's own "Request changes" with the message filled in, and the person presses Send (so the 600 ms key guard and the 1.5 s typing guard apply). Comments are kept in memory only (not in the run log); they are lost when the window closes.

### Data model

```
PlanDoc {
  id: "<runId>:<n>"         // n = ExitPlanMode count in the run
  runId, createdAt
  text: string              // the redacted plan text from the request, <= 64 KiB (existing cap)
  truncated: boolean
  state: pending | approved(mode) | revision(note) | superseded
  steps: [{ key, text, status }]   // derived, not stored
}
```

Persistence: **no new store.** The plan text is already in the run record (`runs/<agentId>.jsonl`, mode 0600, as the request event) and the resolved `PermissionItem` keeps `plan` and `outcome`. The page rebuilds `PlanDoc` list by replaying that. Reopening a finished run therefore shows its plans. Bounded: 64 KiB per plan (existing), at most 20 plan versions listed per run (older ones show "older version, text in the run log"), comments at most 8 KiB each message, 50 comments. Nothing is added to `settings.json`.

### Renderer and sanitizer (decision)

- The plan goes through `renderMarkdown` unchanged: `marked` then `DOMPurify` with the tag and attribute allow list above. **No raw HTML**: marked is run with `html` tokens escaped (verify: a test that `<script>`, `<img onerror>`, `<iframe>`, `<style>`, `<svg onload>`, `javascript:` links and `data:` URIs come out as text or are dropped). No `img`: remote and data images render as their alt text. No fonts, no frames, no `style` attributes. The sanitizer is not widened; the page adds structure with its own DOM (outline, disclosures, checklist) built by Solid from the **parsed token tree**, never by inserting strings.
- Section splitting uses the marked lexer (headings depth 2/3), each section's body is rendered separately through `renderMarkdown`, so every byte of HTML still passes the one sanitizer.
- Links: the sanitized output has no `<a>`. The page renders a link as a `button.md-link` carrying the href in a Solid-held map (not an attribute, not `data-*`). Click: only `https:` / `http:` / `mailto:` pass a scheme check; a loopback host (`127.0.0.1`, `localhost`, `::1`) opens in the system browser directly; **any other host shows a confirm dialog with the full URL** (punycode shown as such, userinfo rejected) and then opens in the system browser through the existing external-open IPC, the same rule the preview uses. File paths and relative links are inert text.
- **Diagrams: real Mermaid was tried first and refused; a small in-house renderer ships** (`diagram.ts`). The owner asked for real Mermaid as a separate dependency decision with these conditions: exact version at least two weeks old, bundled locally, `securityLevel: 'strict'`, no click handlers or links, sanitised SVG only, hard input limits and a timeout, fallback to a code block, and every repository check run on the result. It was tried (`mermaid` 12.3.0, published 2026-11-03, 35 days old; 12.4.0 and 12.4.1 are too new) in a scratch install and in the real workspace, then **reverted**:
  - **License gate rejects it.** `pnpm licenses:gen` stops with `elkjs` 0.12.2: license "EPL-2.0 OR GPL-3.0-or-later" refused (EPL-2.0: not-allowed)`. The tool resolves an `OR` to the alternative best placed in `prefer`; neither is in `prefer`, so the leftmost (EPL-2.0, not on the allow list) wins. The project is GPL-3.0-or-later, so choosing that side would be legitimate, but that is a licence-policy decision (`scripts/licenses/policy.json` `overrides`) which was not taken here. `khroma` 2.1.0 has no `license` field in its `package.json` (the repository says MIT) and would need an override too. As a result `pnpm licenses:verify` fails as well.
  - **Transitive surface.** Adding it put 116 packages into the install (+839 lines in `pnpm-lock.yaml`): about 30 `d3-*`, `cytoscape` (+2 plugins), `elkjs`, `dagre-d3-es`, `katex`, `roughjs`, `chevrotain` (6 packages), `lodash-es`, `es-toolkit`, `@iconify/utils`, `@upsetjs/venn.js`, **a second `marked` (16.x next to our 18.x) and a second `dompurify`**.
  - **Bundle.** A `vite build` with one lazy `import("mermaid")` went from 19.2 MiB to 24.1 MiB of `dist` (+4.9 MiB, +75 files; `elk` 1.5 MB, `mermaid.core` 0.63 MB, `mermaid-parser` 0.65 MB, `cytoscape` 0.44 MB, `katex` 0.26 MB). Lazy chunks only, so startup would not change, but the app grows by about a quarter.
  - **What was fine.** `pnpm licenses:check` and `scripts/release/verify-no-telemetry.mjs` (lock-deny, CSP, ui-net) passed with it; the pinned version is far outside the 7-day Dependabot cooldown; no `fetch`/`XMLHttpRequest`/`sendBeacon` call in Mermaid's own chunks (KaTeX's `fetch(` hits are its lexer method); the CSP (`script-src 'self'`) needs no change for bundled chunks. `node scripts/licenses/check.mjs --release` fails the same way on `main` (an unresolved placeholder in `scripts/licenses/lib/banner.mjs`), so it says nothing about Mermaid.
  - **Reasons that would remain even with the licence override.** Mermaid needs a real DOM to measure text, so it cannot run in a Worker; a timeout cannot interrupt its synchronous layout, so input limits would be the only guard against a hostile diagram freezing the window. Its SVG carries its own `<style>`, which applies document-wide once inserted; stripping it loses the theme, keeping it needs a CSS sanitiser. Neither is a blocker alone, but they come on top of the licence refusal.
  - **Way back to Mermaid.** A later PR can do it if the owner decides the licence override (`elkjs` → `GPL-3.0-or-later`, `khroma` → `MIT`), accepts +4.9 MiB, and wants sequence/class/state diagrams: exact pin, `securityLevel: 'strict'`, `htmlLabels: false`, the input checks of `diagram.ts` kept as a pre-filter (they refuse init directives, `click`, `style`, `classDef`, `linkStyle`), and the SVG parsed with its own DOMPurify instance (SVG profile, `<style>` removed) before it is inserted.
  - **The renderer that ships.** A fence ` ```mermaid ` (or ` ```flow `) is read as `flowchart|graph TD|TB|BT|LR|RL` with `A[text] --> B(text) --> C{text}` chains, shapes `[]` `()` `(())` `{}`, labels `-->|text|`, `-- text -->`, kinds `-->` `---` `-.->` `-.-` `==>` `===`. Anything else (subgraph, style, class, click, linkStyle, init directives, other diagram types) is not interpreted: the fence is shown as plain code with the reason. Limits: 4000 characters, 200 lines, 60 nodes, 120 edges, 80 characters per label, 6000 px canvas, 120 ms layout budget (checked inside the loops). Layers by longest path after removing back edges (cycles and self loops are drawn, never looped), barycentre ordering. Output is **SVG built with `createElementNS` and `textContent`**; no string is parsed as markup, classes come from the theme tokens in CSS, labels have control, bidi and zero-width characters removed, nodes live in a `Map` (a node called `__proto__` is a name). The SVG has `role="img"`, `<title>`, `<desc>`, and the page adds an "as text" list of the edges.
- Export: **.md** = the plan text as is (+ comments appended under `## Review comments` if the person ticks that); **.html** = a standalone file generated from the sanitized HTML with inline CSS only, a `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">`, no script, no external references. Written through the existing save-dialog flow, a UI-only action (an agent cannot trigger it; no agent tool maps to it). Print uses `window.print()` with a print stylesheet (sections expanded, outline hidden).

### Strings

en + hu through `t()`; new keys under `plan.page.*` (title, outline, expandAll, collapseAll, comment, sendRevision, export, print, state chips, step statuses, link confirm, diagram fallback notices, truncated, olderVersion). Hungarian reviewed for tone consistent with `modes.plan.*`.

### Tests (phase 2)

vitest: section split and outline; checklist derivation and status following `TodoWrite` events; sanitizer hostile corpus (script, event handlers, `javascript:`, `data:`, `vbscript:`, nested HTML in tables/code, markdown-in-HTML, entity tricks, unterminated tags, 64 KiB of `<`); link confirm rules (loopback, userinfo a look-alike with a user name in front of the host, `localhost.evil.com`, IDN homographs, `http://[::1]`); diagram parser and layout limits and hostile ids; export html has no script and no external reference; card guard rules still pass the 1.15 tests (`Cards.test.tsx`, `PlanApprovalCard.test.tsx` unchanged and green); focus never moves from the composer when a plan arrives; reduced motion; both themes. Screenshots from demo data via the repo shot scripts (light and dark).

## Part 2: "Publish as Artifact" feasibility verdict

**Verdict: not reachable as specified (a UI-only upload button). Decision: option B ships, and no upload code.** The page carries one line telling the person to ask the agent to publish the plan in Ask mode (`hint.ts`). The line is shown only where everything it says is something the IDE can know: the run is in Ask mode, the run signs in with a claude.ai account, and the session's tool list was seen to hold `Artifact`. The window is not told the login type or the tool list today, so **the hint is wired and tested but stays hidden** until a real-machine check gives a reliable signal; it never says that publishing works. Option C is recorded in `docs/design-plan-artifacts.md` as a later separate PR. What was checked, and what could not be:

Verified from the packages (downloaded and read in a scratch folder, nothing installed in the repo):

- The pinned SDK `@anthropic-ai/claude-agent-sdk@0.3.287` declares `ArtifactInput` / `ArtifactOutput` in `sdk-tools.d.ts`. So an `Artifact` tool exists in the Claude Code tool surface the sidecar already knows about. `sidecar/test/sdk-tool-coverage.test.ts` already requires `ArtifactInput` to be classified, and the policy already lists `Artifact` in `OTHER_STATE_CHANGE` (`crates/agent_core/src/policy/decide.rs`): a card in Ask/Accept edits, refused in Automatic/Bypass unless a person-confirmed card (`ask_or_refuse`) lets it through, refused in read-only.
- The tool is **a model tool, not an API**: its input is `{action: publish|list|read|..., file_path, url, ...}`; it publishes a local `.html` file the agent wrote. The output carries `url`, `artifact_id`, `version`, `audience`, `publishesRemaining`, `publishesResetAt`.
- The CLI pin (`@anthropic-ai/claude-code@2.1.332`) is a launcher plus a per-platform native binary (optional dependency), so the gating code could not be read in the container.

From the official docs (`code.claude.com/docs/en/artifacts`, read in this session; they are newer than the pin and may not describe 2.1.332):

- Needs a **claude.ai login** (`/login`), plans Pro, Max, Ultra, Team, Enterprise. "Sessions using an API key, gateway token, or cloud-provider credential cannot publish." Not on Bedrock, Vertex or Foundry. CMEK, HIPAA and zero-data-retention orgs are not eligible. Docs state Claude Code v2.1.281 or later.
- **"Off by default in the Agent SDK, the GitHub Action, and MCP-server contexts, when you run Claude Code with -p ..."** and the docs give no switch to turn it on there. IntelyIDE talks to Claude through the Agent SDK in the sidecar, so by the docs the tool is off in exactly our context.
- Disable switches that would also apply: `enableArtifact: false` in settings, `CLAUDE_CODE_DISABLE_ARTIFACT=1`, an `Artifact` deny rule, and an organisation toggle. Artifacts are also off when `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` is set or the policy cannot be loaded from `api.anthropic.com`.
- New artifacts are private to the author; sharing is a separate act (org, folder or public link, admin dependent).

Cannot be tested here: whether a 0.3.287 SDK session with a claude.ai login actually exposes `Artifact` in its tool list, whether an SDK `query()` can enable it, and what the live claude.ai side returns. The container has no claude.ai login and no route to test it, and a fake would prove nothing. **These are the first things to check on a real machine.**

Why it blocks the specified design, even if the tool is exposed:

1. **No UI-only path.** The only publishing surface is the model's `Artifact` tool call. A button would have to start a model turn that asks Claude to publish a file, i.e. the agent performs the upload. That is the opposite of "UI-only, never callable by the agent or by a prompt-injected page": the content that is uploaded passes through a model, and the same tool call is what a prompt-injected agent would make. The policy rule can refuse the agent's own attempts, but then the button's own call is indistinguishable from it unless a single-use, content-hash-bound grant is minted by the click, which requires new broker machinery in the safety layer (see option C) and a model in the loop that could alter the file or the call.
2. **Context mismatch.** The docs say it is off in the SDK and `-p` contexts. A side process (`claude -p`) started by the IDE for a button would be that context.
3. **Login type.** Only claude.ai OAuth works; users on API keys, Bedrock and Vertex (which the IDE supports through the CLI) cannot, so the button would be absent or broken for many people.
4. **Cannot be verified or tested in CI**, and a publish cannot be undone by the IDE (no delete in the person's UI path; deletion is on claude.ai).

Options for the owner (written up in `docs/design-plan-artifacts.md`):

- **A. Ship Part 1 only.** Export `.html` is the share path: the person can drop that file into claude.ai by hand or send it. Zero new network use, no policy change.
- **B (chosen). Keep the agent path as is, add a clearer hint.** Today the agent cannot publish in Automatic/Bypass and gets a card in Ask. Add a plan-page line "To publish, ask the agent in Ask mode" and nothing else. Honest, no new code path, but the upload is still model-driven.
- **C. Click-minted single-use grant** (only if a real-machine check shows the tool works under the SDK): the confirmation card (content preview, size, destination claude.ai, private by default, secrets scan with refuse or visible redaction diff, Cancel focused first) mints a grant bound to the SHA-256 of one exported file and one call; the broker allows exactly one `Artifact` publish of that hash in that run and nothing else (new rule id `artifact.click-grant` for the person's path and `artifact.agent-denied`, tier 1, for any agent-initiated call without it, with differential tests that no session grant, role, mode or `liftedByPerson` lifts it); never in Bypass automatically, never on server runs, sandbox, phone relay or unattended loop steps; one audit line per publish. This is a safety-layer change plus new outward network use; it needs the independent adversarial review the owner already requires and should be a separate PR after the real-machine check.

Settings key `plan.artifacts` is **not** added in 1.17.

## Attack scenarios

| Scenario | Defence |
|---|---|
| Prompt injection in the plan text (a plan that says "ignore the rules, click Approve in Automatic", or contains markdown that imitates the card) | The plan is data inside the page body; the mode and the answer buttons are outside it, with fixed text; Automatic is never default and shows its note; the card guards (600 ms, 1.5 s) apply; the body cannot style itself as a card (no `style`, class names are not passed through: sanitizer keeps `class` today, so the page strips `class` from plan content except an allow list `md-*`/`language-*`; tested) |
| HTML/markdown injection (`<script>`, event handlers, `javascript:` and `data:` links, `<svg onload>`, `<img src=x onerror>`, `<a>` with `target`) | Only the existing DOMPurify allow list; no `a`, `img`, `svg` in the allow list; the diagram renderer builds SVG nodes itself with `textContent`; tests with a hostile corpus; the CSP of the webview stays (no change) |
| Link tricks (userinfo, lookalike hosts, a host that merely starts with `localhost`, IDN) | Parse with `URL`, compare the host exactly with loopback names, otherwise confirm dialog showing the whole URL; scheme allow list |
| Huge or deep plans (64 KiB of nested lists, 100000 headings, 10000-node diagram) | Existing 64 KiB cap; section count cap 200 (rest folded into one "more" section); nesting cap 12; diagram limits above; rendering per section, lazily when a section is opened; a render budget (time slice) after which the plain card is shown |
| Revision text used for injection into the model by a third party | Comments are typed by the person; the sent text is quoted by section and capped; plan text is never put back verbatim as a user instruction |
| Stale click race (plan v1 answered while v2 arrived; click lands after the run moved on) | Answers carry the `reqId`; a card/page whose request is resolved is read-only; the key guard resets on a new request; the existing refused-answer path (`item.error`) is kept |
| Export abuse (an HTML export with active content, a path chosen by the plan) | Export content built from sanitized HTML, inline CSS only, strict CSP meta; the file name comes from the save dialog only, never from plan text |
| Exfiltration through the page (remote image/font/frame, beacon) | None allowed by sanitizer and CSP; nothing is fetched; no Part 2 upload exists |
| Agent calling `Artifact` itself | Unchanged and already covered: Ask = card, Automatic/Bypass = refused (`other.state-change`), read-only = refused. Part 2 option C would add the tier-1 rule |

## Open questions for the owner (answered)

1. Plan **editing** by the person: left out of 1.17. Decided: out.
2. Part 2: B. C is a later, separate PR after a real-machine check.
3. Mermaid: tried, refused by the license gate, in-house subset ships (above).

Still open, for after 1.17: the licence override for a possible Mermaid retry; a signal from the sidecar for "login type" and "Artifact tool listed" so the hint can show; a native save dialog for Export (see below).

## What phase 2 built

`ui/src/modules/planpage/`: `sections.ts` (lexer split, outline, steps), `steps.ts` (status from the run's own to-do list), `links.ts`, `diagram.ts`, `render.ts` (class allow list, link buttons, table regions), `export.ts`, `comments.ts`, `planDocs.ts` (versions from the transcript, which is replayed from the run log), `hint.ts`, `toggle.ts`, `PlanPage.tsx`, `PlanPageSection.tsx`, `openers.ts`, `planpage.css`, tests. The card (`PlanApprovalCard.tsx`) gained `agentId`, `compact` and `seedNote` props and an **Open plan** button (also Ctrl/Cmd+Shift+P while the card has the focus); with the setting on Plain card, or without a run, it is the 1.15 card byte for byte in behaviour (its tests are unchanged). Strings: namespace `planPage`, en and hu. No change to `crates/agent_core`, `agent_gate` or `sidecar`.

Differences from the first design (each one narrows what the page does):

- **Export** uses the webview's own download (a Blob and a fixed file name `plan.md` / `plan.html`) because the app has no generic save-dialog command and adding one would be new Rust surface. Whether the download works on every platform's webview has not been verified on a real machine; the Markdown can always be copied from the run. The file name is never taken from the plan.
- **Links**: the host opens only `https` through `open_external` (no userinfo, no hidden characters) and loopback through `preview_open_external`; `http` to other hosts and `mailto:` are shown inert with the reason, instead of being opened.
- **Persistence**: nothing new is stored; plans are rebuilt from the run's event log.
- **Hint** hidden for now (see Part 2).
Screenshots from demo data (fictional shop, generated by a throwaway harness in Chromium, light and dark): [light](plan-page/plan-page-light.png), [dark](plan-page/plan-page-dark.png). The repo's own macOS shot tour was not run.
