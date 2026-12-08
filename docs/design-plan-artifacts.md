# Design: publishing a plan as a claude.ai Artifact (not shipped in 1.17)

Status: **decided: option B (a hint on the plan page, no upload code); option C is a later, separate PR.** Decision record for the optional "Publish as Artifact" part of the plan page. The full analysis is in [design-plan-page.md](design-plan-page.md#part-2-publish-as-artifact-feasibility-verdict); this page lists what blocks and what the options are.

## What blocks

1. The Artifact tool is a **model tool** (`ArtifactInput` in the pinned SDK 0.3.287). There is no API the IDE can call by itself, so a button would make the model do the upload. That cannot be "UI-only, never callable by the agent".
2. The official docs say it is **off by default in the Agent SDK and in `claude -p` contexts** and give no switch to turn it on there; IntelyIDE's runs use the SDK.
3. It needs a **claude.ai login** (Pro, Max, Ultra, Team, Enterprise); API key, gateway, Bedrock, Vertex and Foundry sessions cannot publish; CMEK, HIPAA and zero-data-retention orgs are excluded.
4. **Not verifiable here.** The CLI pin 2.1.332 is a native binary and the container has no claude.ai login, so whether a 0.3.287 SDK session exposes `Artifact`, and what claude.ai answers, was not tested. Docs read in this session may be newer than the pin.

## What already holds today

`Artifact` is classified in `OTHER_STATE_CHANGE` (`crates/agent_core/src/policy/decide.rs`) and required by `sidecar/test/sdk-tool-coverage.test.ts`: a card in Ask and Accept edits, refused in Automatic and Bypass (`other.state-change`), refused in read-only runs.

## Options

- **A.** Part 1 only. The `.html` export is the way to share a plan.
- **B (chosen by the owner for 1.17).** A, plus one line on the page: publishing is done by asking the agent in Ask mode, where the existing card appears. The line is shown only where the IDE can know it is true (Ask mode, claude.ai login, `Artifact` in the session tool list) and never says it works; the window does not know the last two yet, so it is hidden until the real-machine checks below give a signal (`ui/src/modules/planpage/hint.ts`). No Publish button, no upload code, no settings key.
- **C.** A click-minted, single-use grant bound to the hash of one exported file, with a confirmation card, secrets scan, audit line and a tier-1 rule refusing every agent-initiated call. Only after a real-machine check shows the tool works under the SDK; a later separate PR (not part of 1.17), with independent adversarial review (it changes the safety layer and adds outward network use; `docs/privacy.md` would say "when you click Publish, this content is sent to claude.ai through your Claude login").

## Checks to run on a real machine before C

1. In a sidecar session with a claude.ai login, does the tool list contain `Artifact`? With `settingSources`/env as the IDE sets them?
2. Does `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` or the IDE's env allow list switch it off?
3. What `audience` does the output report for a new artifact, and is there a way to delete it from the tool?
