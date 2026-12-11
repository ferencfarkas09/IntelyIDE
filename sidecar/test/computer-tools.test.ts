// "Let this run use my Chrome / Terminal": what the sidecar tells the broker (it classifies, Rust decides), the tab bookkeeping, the
// terminal tools' forwarding, the isolation allowance and the card options. No CLI, no extension, no model.
import { describe, expect, it } from 'vitest';
import {
  CHROME_SERVER, computerCall, noteChromeCall, scrubUrl, TabTracker, TERMINAL_SERVER, terminalHandlers,
  type ComputerCtx,
} from '../src/adapters/claude-sdk/computer-tools.js';
import { isolationLeak } from '../src/adapters/claude-sdk/facts.js';
import { ToolGate } from '../src/adapters/claude-sdk/gate.js';
import { intentFor } from '../src/adapters/claude-sdk/intent.js';
import { offeredOptions } from '../src/permission-options.js';
import { SeqSink, TurnGuard } from '../src/turn.js';
import type { PolicyClient, PolicyDecision, WireEvent } from '../src/types.js';

const ctx = (o: Partial<ComputerCtx> = {}): ComputerCtx => ({ epoch: 7, chrome: true, terminal: true, tabs: new TabTracker(), ...o });
const chromeTool = (t: string) => `mcp__${CHROME_SERVER}__${t}`;

describe('the facts of a Chrome call', () => {
  it('carry the epoch, the navigate target and the code; nothing of the model\'s own claims', () => {
    const c = ctx();
    const nav = intentFor(chromeTool('navigate'), { url: 'https://example.com/a?token=1', tabId: 5, grant: 'all', allow: true, computer: { epoch: 99 } }, undefined, undefined, c);
    expect(nav).toMatchObject({ class: 'mcp', server: CHROME_SERVER, computer: { epoch: 7, origin: 'https://example.com/a?token=1' } });
    expect(JSON.stringify(nav)).not.toContain('99');
    expect(JSON.stringify(nav)).not.toContain('"grant"');
    const js = intentFor(chromeTool('javascript_tool'), { tabId: 5, code: 'document.title' }, undefined, undefined, c);
    expect(js.computer).toMatchObject({ epoch: 7, text: 'document.title' });
  });

  it('without the run\'s switch nothing is attached (the broker refuses: no epoch)', () => {
    expect(intentFor(chromeTool('navigate'), { url: 'https://example.com' }).computer).toBeUndefined();
  });

  it('a call on a tab uses the address the IDE learned, and says nothing when it does not know it', () => {
    const c = ctx();
    expect(computerCall(CHROME_SERVER, 'read_page', { tabId: 5 }, c)).toEqual({ epoch: 7 });
    c.tabs.learn('tabs_context_mcp', {}, JSON.stringify({ tabs: [{ tabId: 5, url: 'https://docs.example.org/guide?x=secret#frag', title: 'Guide' }] }));
    expect(computerCall(CHROME_SERVER, 'read_page', { tabId: 5 }, c)).toMatchObject({ origin: 'https://docs.example.org/guide' });
    expect(scrubUrl('https://a.example/b?c=d#e')).toBe('https://a.example/b');
  });

  it('a click, a form fill or a script makes the page unknown until it is read again', () => {
    const c = ctx();
    c.tabs.set('5', 'https://example.com/');
    for (const tool of ['computer', 'form_input', 'javascript_tool']) {
      c.tabs.set('5', 'https://example.com/');
      noteChromeCall(tool, { tabId: 5 }, c);
      expect(computerCall(CHROME_SERVER, 'read_page', { tabId: 5 }, c)?.origin, tool).toBeUndefined();
    }
    c.tabs.learn('read_page', { tabId: 5 }, JSON.stringify({ tabId: 5, url: 'https://example.com/next' }));
    expect(computerCall(CHROME_SERVER, 'read_page', { tabId: 5 }, c)?.origin).toBe('https://example.com/next');
  });

  it('a navigate result teaches the address even when the extension prints no URL', () => {
    const c = ctx();
    c.tabs.learn('navigate', { tabId: 9, url: 'https://example.com/x' }, 'Navigated');
    expect(c.tabs.originOf('9')).toBe('https://example.com/x');
  });

  it('flags a password-like field, and splits a batch into its actions', () => {
    const c = ctx();
    expect(computerCall(CHROME_SERVER, 'form_input', { tabId: 1, ref: 'input[name=password]', value: 'x' }, c)?.sensitiveField).toBe(true);
    expect(computerCall(CHROME_SERVER, 'form_input', { tabId: 1, ref: 'input[name=q]', value: 'x' }, c)?.sensitiveField).toBeUndefined();
    const b = computerCall(CHROME_SERVER, 'browser_batch', { actions: [{ tool: 'navigate', input: { url: 'https://example.com' } }, { tool: 'mcp__claude-in-chrome__read_page', input: { tabId: 3 } }] }, c);
    expect(b?.batch?.map((s) => s.tool)).toEqual(['navigate', 'read_page']);
    expect(b?.batch?.[0]?.origin).toBe('https://example.com');
    // not splittable = empty batch, which the broker turns into a once-only card
    expect(computerCall(CHROME_SERVER, 'browser_batch', { weird: true }, c)?.batch).toEqual([]);
    expect(computerCall(CHROME_SERVER, 'browser_batch', { actions: [{ nope: 1 }] }, c)?.batch).toEqual([]);
  });

  it('an upload names its path', () => {
    expect(computerCall(CHROME_SERVER, 'file_upload', { tabId: 1, paths: ['/r/a.txt'] }, ctx())?.path).toBe('/r/a.txt');
  });
});

describe('the Agent terminal', () => {
  it('carries the command and the epoch', () => {
    const i = intentFor(`mcp__${TERMINAL_SERVER}__terminal_run`, { command: 'ls -la' }, undefined, undefined, ctx());
    expect(i).toMatchObject({ class: 'mcp', server: TERMINAL_SERVER, computer: { epoch: 7, text: 'ls -la' } });
  });

  it('forwards to the host with the session\'s epoch and passes a refusal on, redacted', async () => {
    const calls: unknown[][] = [];
    const host = {
      run: async (...a: unknown[]) => { calls.push(['run', ...a]); return { status: 'refused', reason: 'the terminal is not at an idle shell prompt' }; },
      read: async (...a: unknown[]) => { calls.push(['read', ...a]); return { status: 'ok', output: 'token sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 done', idle: true }; },
      interrupt: async (...a: unknown[]) => { calls.push(['interrupt', ...a]); return { status: 'interrupted' }; },
    };
    const h = terminalHandlers({ agentId: 'a1', epoch: 7, host, sink: { emit() {} } as never });
    const r = await h.run({ command: 'ls' });
    expect(r.isError).toBe(true);
    expect(JSON.parse(r.content[0]!.text)).toMatchObject({ status: 'refused' });
    const read = await h.read({});
    expect(read.content[0]!.text).not.toContain('sk-ant-api03');
    await h.interrupt();
    expect(calls).toEqual([['run', 'a1', 7, 'ls'], ['read', 'a1', 7, 60], ['interrupt', 'a1', 7]]);
  });

  it('a host that throws is a refusal, not a crash', async () => {
    const boom = async () => { throw new Error('host gone'); };
    const h = terminalHandlers({ agentId: 'a1', epoch: 1, host: { run: boom, read: boom, interrupt: boom }, sink: { emit() {} } as never });
    expect((await h.run({ command: 'ls' })).isError).toBe(true);
  });
});

describe('isolation', () => {
  const init = (names: string[]) => ({ mcp_servers: names.map((name) => ({ name, status: 'connected' })), plugins: [] });
  it('Chrome is allowed only as exactly its own name, and only when it was expected', () => {
    expect(isolationLeak(init([CHROME_SERVER]), [CHROME_SERVER])).toBeNull();
    expect(isolationLeak(init([CHROME_SERVER]), [])).toMatch(/claude-in-chrome/);
    expect(isolationLeak(init(['claude-in-chrome-2', CHROME_SERVER]), [CHROME_SERVER])).toMatch(/claude-in-chrome-2/);
    expect(isolationLeak(init(['computer-use']), [CHROME_SERVER, TERMINAL_SERVER])).toMatch(/computer-use/);
  });
});

describe('card options', () => {
  const card = (rule: string, onceOnly: boolean) => ({ decision: 'deny', by: 'hardStop', rule, confirm: { kind: 'computer', rule, scope: 's', repo: '/r', ...(onceOnly ? { onceOnly: true } : {}) } }) as unknown as PolicyDecision;
  it('an ordinary origin or terminal session offers once, like this, everything for the run', () => {
    expect(offeredOptions(card('chrome.origin', false))).toEqual(['allow_once', 'allow_run', 'allow_all', 'deny']);
    expect(offeredOptions(card('term.session', false))).toEqual(['allow_once', 'allow_run', 'allow_all', 'deny']);
  });
  it('a sensitive page, a script, an upload and a recording offer once and no (never "everything")', () => {
    for (const r of ['chrome.sensitive-category', 'chrome.unknown-origin', 'chrome.file-upload', 'chrome.record', 'chrome.js', 'chrome.network-read', 'chrome.batch']) {
      expect(offeredOptions(card(r, true)), r).toEqual(['allow_once', 'deny']);
    }
  });
});

describe('the gate', () => {
  function rig(policy: PolicyClient, computer?: ComputerCtx) {
    const out: WireEvent[] = [];
    const guard = new TurnGuard(new SeqSink((e) => out.push(e)));
    guard.beginTurn();
    const gate = new ToolGate({ agentId: 'a1', provider: 'claude', policy, sink: guard, denied: new Set(), mode: () => 'bypass', ...(computer ? { computer } : {}) });
    return { gate, out };
  }
  const hook = (g: ToolGate, tool: string, input: unknown, id = 't1') =>
    g.preToolUse({ hook_event_name: 'PreToolUse', tool_name: tool, tool_input: input, tool_use_id: id } as never, id, { signal: new AbortController().signal });

  it('asks Rust with the epoch and learns the page from the result of a tab tool', async () => {
    const seen: any[] = [];
    const c = ctx();
    const { gate } = rig({ decide: async (r) => { seen.push(r.intent); return { decision: 'allow', by: 'default' }; } }, c);
    await hook(gate, chromeTool('navigate'), { tabId: 4, url: 'https://example.com/x' }, 'n1');
    gate.noteResult('n1', false, JSON.stringify({ tabId: 4, url: 'https://example.com/x' }));
    await hook(gate, chromeTool('read_page'), { tabId: 4 }, 'r1');
    expect(seen[0].computer).toMatchObject({ epoch: 7, origin: 'https://example.com/x' });
    expect(seen[1].computer).toMatchObject({ epoch: 7, origin: 'https://example.com/x' });
    // a click on that tab: the next call is sent without an origin
    await hook(gate, chromeTool('computer'), { tabId: 4, action: 'left_click' }, 'c1');
    await hook(gate, chromeTool('read_page'), { tabId: 4 }, 'r2');
    expect(seen[3].computer.origin).toBeUndefined();
  });

  it('a tier-2 refusal of Rust becomes a card with the offer, and Deny reaches the model with the stop text', async () => {
    const d: PolicyDecision = { decision: 'deny', by: 'hardStop', reason: 'act as you on https://example.com', rule: 'chrome.origin', confirm: { kind: 'computer', rule: 'chrome.origin', scope: 'chrome.origin: https://example.com', repo: '/r', like: { kind: 'computer', head: ['chrome', 'origin', 'https://example.com'] } } as never };
    const { gate, out } = rig({ decide: async () => d }, ctx());
    const r = await hook(gate, chromeTool('navigate'), { tabId: 1, url: 'https://example.com' });
    expect((r as any).hookSpecificOutput.permissionDecision).toBe('ask');
    const pending = gate.canUseTool(chromeTool('navigate'), { tabId: 1, url: 'https://example.com' }, { toolUseID: 't1', signal: new AbortController().signal } as never);
    await new Promise((res) => setTimeout(res, 10));
    const req = out.find((e) => e.kind === 'permission.request') as any;
    expect(req.confirm.kind).toBe('computer');
    expect(req.options).toEqual(['allow_once', 'allow_run', 'allow_all', 'deny']);
    gate.answer(req.reqId, { outcome: 'deny' });
    expect(await pending).toMatchObject({ behavior: 'deny' });
  });

  it('a Stop (cancelPending) before the click leaves nothing to answer', async () => {
    const d: PolicyDecision = { decision: 'deny', by: 'hardStop', rule: 'chrome.record', reason: 'rec', confirm: { kind: 'computer', rule: 'chrome.record', scope: 's', repo: '/r', onceOnly: true } as never };
    const { gate, out } = rig({ decide: async () => d }, ctx());
    await hook(gate, chromeTool('gif_creator'), { tabId: 1 });
    const pending = gate.canUseTool(chromeTool('gif_creator'), { tabId: 1 }, { toolUseID: 't1', signal: new AbortController().signal } as never);
    await new Promise((res) => setTimeout(res, 10));
    const req = out.find((e) => e.kind === 'permission.request') as any;
    gate.cancelPending('cancelled');
    expect(await pending).toMatchObject({ behavior: 'deny' });
    expect(gate.answer(req.reqId, { outcome: 'allow' }), 'the answer after the Stop finds no request').toBe(false);
  });
});
