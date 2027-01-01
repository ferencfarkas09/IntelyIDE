// A brace group inside another one is an error for ripgrep: the gate hands on the same pattern with one level, and nothing else of the call.
import { describe, expect, it } from 'vitest';
import { ToolGate } from '../src/adapters/claude-sdk/gate.js';
import { flattenGlob, readableSearch } from '../src/adapters/claude-sdk/search-glob.js';
import { SeqSink, TurnGuard } from '../src/turn.js';
import type { PolicyDecision } from '../src/types.js';

describe('flattenGlob', () => {
  it.each([
    ['{a,b/{c,d}}/**/*.{js,ts}', '{a,b/c,b/d}/**/*.{js,ts}'],
    ['{a/{b,d},c}/**/*.{js,ts}', '{a/b,a/d,c}/**/*.{js,ts}'],
    ['{{a,b},c}', '{a,b,c}'],
    ['{a{1,2}{x,y},b}', '{a1x,a1y,a2x,a2y,b}'],
    ['{a,{b,{c,d}}}.js', '{a,b,c,d}.js'],
    ['{a{,.test},b}.ts', '{a,a.test,b}.ts'],
    ['{src/[{,}]{a,b}}', '{src/[{,}]a,src/[{,}]b}'],
  ])('%s becomes %s', (was, now) => expect(flattenGlob(was)).toBe(now));

  it('leaves groups nested beyond reason alone instead of running out of stack', () => {
    const g = '{'.repeat(20_000) + 'a' + '}'.repeat(20_000);
    expect(flattenGlob(g)).toBe(g);
  });
  it.each(['**/*.{js,ts}', '{a,b}/{c,d}/*.js', '*.js', '', '{a,b', '{a,{b,c}', 'a}b', '\\{a,{b,c}', '[{a{b', '{a,\\{b,c\\}}', '!{a,b}/**'])('leaves %j as it is', (g) => expect(flattenGlob(g)).toBe(g));

  it('leaves a pattern that would grow without bound as it is', () => {
    const wide = `{${Array.from({ length: 20 }, (_, i) => `a${i}`).join(',')}}`;
    const g = `{${wide}${wide}${wide},z}`;
    expect(flattenGlob(g)).toBe(g);
  });
});

describe('readableSearch', () => {
  it('changes the file pattern only, and only of a search call', () => {
    const input = { pattern: '{a,{b,c}}', path: '/r', glob: '{a,{b,c}}/*.js' };
    expect(readableSearch('Grep', input)).toEqual({ pattern: '{a,{b,c}}', path: '/r', glob: '{a,b,c}/*.js' });
    expect(readableSearch('Glob', { pattern: '{a,{b,c}}/*.js', path: '/r' })).toEqual({ pattern: '{a,b,c}/*.js', path: '/r' });
    expect(input.glob).toBe('{a,{b,c}}/*.js');
    for (const [tool, i] of [['Bash', { command: 'ls {a,{b,c}}' }], ['Read', { file_path: '{a,{b,c}}' }], ['Grep', { pattern: '{a,{b,c}}' }], ['Grep', { glob: 3 }], ['Grep', null], ['Glob', { pattern: '*.js' }]] as const) expect(readableSearch(tool, i)).toBeUndefined();
  });
});

describe('the gate', () => {
  const gateFor = (d: PolicyDecision, seen: unknown[] = []) =>
    new ToolGate({ agentId: 'a1', provider: 'claude', policy: { decide: async (r: { intent: unknown }) => { seen.push(r.intent); return d; } }, sink: new TurnGuard(new SeqSink(() => undefined)), denied: new Set(), mode: () => 'ask', lastText: () => undefined, noteMode: () => undefined } as never);
  const input = { pattern: 'x', path: '/r', glob: '{a,{b,c}}/*.js' };
  const call = (g: ToolGate, i: unknown = input) => g.preToolUse({ hook_event_name: 'PreToolUse', tool_name: 'Grep', tool_input: i, tool_use_id: 't1' } as never, 't1', { signal: new AbortController().signal });

  it('respells the pattern of an allowed search without allowing the call itself', async () => {
    const r = await call(gateFor({ decision: 'allow', by: 'saved' }));
    expect(r).toEqual({ continue: true, hookSpecificOutput: { hookEventName: 'PreToolUse', updatedInput: { ...input, glob: '{a,b,c}/*.js' } } });
    expect(JSON.stringify(r)).not.toContain('permissionDecision');
  });
  it('leaves a readable pattern, a refusal and a question alone', async () => {
    expect(await call(gateFor({ decision: 'allow', by: 'saved' }), { pattern: 'x', glob: '*.js' })).toEqual({ continue: true });
    expect(JSON.stringify(await call(gateFor({ decision: 'deny', by: 'hardStop', reason: 'no' })))).not.toContain('updatedInput');
    expect(JSON.stringify(await call(gateFor({ decision: 'ask', by: 'roleDeny' })))).not.toContain('updatedInput');
  });
  it('hands the readable pattern on after the person was asked', async () => {
    const r = await gateFor({ decision: 'allow', by: 'saved' }).canUseTool('Grep', input, { signal: new AbortController().signal, toolUseID: 't2' } as never);
    expect(r).toMatchObject({ behavior: 'allow', updatedInput: { glob: '{a,b,c}/*.js', path: '/r' } });
  });
});
