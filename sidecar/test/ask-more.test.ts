// "Ask more, block less": the buttons a card offers, and the CLI's own prompts for a call a person let through.
import { describe, expect, it } from 'vitest';
import { ToolGate } from '../src/adapters/claude-sdk/gate.js';
import { offeredOptions } from '../src/permission-options.js';
import { SeqSink, TurnGuard } from '../src/turn.js';
import type { PolicyClient, PolicyDecision, WireEvent } from '../src/types.js';

const offer = { kind: 'command', rule: 'exec.auto.outside-jail', scope: 'exec.auto.outside-jail: cat /data/x.csv', repo: '/work' } as const;

describe('offeredOptions', () => {
  it('offers everything on every card but a message to another run and a once-only secret card', () => {
    expect(offeredOptions({ decision: 'ask', by: 'default' } as PolicyDecision)).toEqual(['allow_once', 'allow_all', 'deny']);
    expect(offeredOptions({ decision: 'ask', by: 'default', sessionAllow: { kind: 'exec', scope: 'git add' } } as PolicyDecision)).toEqual(['allow_once', 'allow_run', 'allow_all', 'deny']);
    expect(offeredOptions({ decision: 'ask', by: 'default', rule: 'peer.ask' } as PolicyDecision)).toEqual(['allow_once', 'deny']);
    // a card with a "like this" pattern, and one that can be allowed once only (no pattern): "everything" is offered on both
    expect(offeredOptions({ decision: 'deny', by: 'roleDeny', confirm: { ...offer, like: { kind: 'exec', head: ['cat'], dir: '/data' } } } as PolicyDecision)).toEqual(['allow_once', 'allow_run', 'allow_all', 'deny']);
    expect(offeredOptions({ decision: 'deny', by: 'roleDeny', confirm: { ...offer, onceOnly: true } } as PolicyDecision)).toEqual(['allow_once', 'allow_all', 'deny']);
    // a secret card of a run whose folder is the home folder: "everything" does not reach it, so it is not offered
    expect(offeredOptions({ decision: 'deny', by: 'hardStop', confirm: { kind: 'secretFile', rule: 'read.never-read', scope: '/home/u/.env', repo: '/home/u', onceOnly: true } } as PolicyDecision)).toEqual(['allow_once', 'deny']);
  });
});

function rig(policy: PolicyClient) {
  const out: WireEvent[] = [];
  const guard = new TurnGuard(new SeqSink((e) => out.push(e)));
  guard.beginTurn();
  const gate = new ToolGate({ agentId: 'a1', provider: 'claude', policy, sink: guard, denied: new Set(), cwd: '/work', runDirs: ['/work'], mode: () => 'automatic', lastText: () => undefined, noteMode: () => {} });
  return { gate, out };
}
const opts = (id: string, extra: Record<string, unknown> = {}) => ({ toolUseID: id, signal: new AbortController().signal, ...extra }) as never;

describe('a call a person let through', () => {
  it('answers the CLI boundary prompt for it, and still refuses the CLI sensitive-file prompt', async () => {
    // a standing grant lifted Automatic's refusal (the decision carries the used grant)
    const lifted: PolicyDecision = { decision: 'allow', by: 'saved', rule: 'exec.auto.outside-jail', reason: 'a person allowed this', usedGrants: [{ offer: { ...offer, like: { kind: 'exec', head: ['cat'], dir: '/data' } }, via: 'like' }] };
    const { gate } = rig({ decide: async () => lifted });
    expect(await gate.canUseTool('Bash', { command: 'cat /data/x.csv' }, opts('l1', { blockedPath: '/data/x.csv' }))).toMatchObject({ behavior: 'allow' });
    expect(await gate.canUseTool('Bash', { command: 'cat /data/x.csv' }, opts('l2', { decisionReason: 'Contains command_substitution' }))).toMatchObject({ behavior: 'allow' });
    const sensitive = await gate.canUseTool('Write', { file_path: '/data/.bashrc' }, opts('l3', { decisionReason: 'Claude requested permissions to edit /data/.bashrc which is a sensitive file.' }));
    expect(sensitive).toMatchObject({ behavior: 'deny' });
  });

  it('keeps refusing the CLI boundary prompt for a call nobody let through (Automatic stays inside its folders)', async () => {
    const plain: PolicyDecision = { decision: 'allow', by: 'default', rule: 'exec.auto', reason: 'clean' };
    // the pseudo tool of the CLI prompt is refused by Rust without an offer here
    const { gate } = rig({ decide: async (r) => (r.intent.tool === 'intely:cli-prompt' ? { decision: 'deny', by: 'hardStop', rule: 'cli.prompt-denied', reason: 'no' } : plain) });
    expect(await gate.canUseTool('Bash', { command: 'cat x' }, opts('p1', { blockedPath: '/data/x.csv' }))).toMatchObject({ behavior: 'deny' });
  });
});
