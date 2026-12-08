// The one-line hint of the plan page: "ask the agent to publish this plan as a claude.ai Artifact". The IDE has no button and no
// upload code for this; publishing is the agent's own Artifact tool and its normal permission card. So the hint is shown only
// when everything it says is something the IDE can know, and it never says that publishing works.
export interface ArtifactFacts {
  /** The run's current mode. */
  mode: string | undefined;
  /** True only when the run signs in with a claude.ai account (not an API key, gateway, Bedrock, Vertex or Foundry). */
  claudeAiLogin: boolean | undefined;
  /** True only when the session's tool list was seen to hold `Artifact`. */
  toolListed: boolean | undefined;
}

export const showArtifactHint = (f: ArtifactFacts): boolean => f.mode === "ask" && f.claudeAiLogin === true && f.toolListed === true;

/**
 * What the IDE knows today. The mode is known; the login type and the session's tool list are not reported to the window, and
 * the SDK's behaviour could not be checked without a real claude.ai login (docs/design-plan-artifacts.md), so both stay
 * unknown and the hint stays hidden until a real-machine check gives a reliable signal.
 */
export const artifactFacts = (mode: string | undefined): ArtifactFacts => ({ mode, claudeAiLogin: undefined, toolListed: undefined });
