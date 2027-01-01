// What the chat shows besides text: the task list built from Claude's task tools, and the pictures a tool returned.
import { describe, expect, it } from 'vitest';
import { mapUpdate, newMapState as acpState } from '../src/adapters/acp/map.js';
import { mapRaw, newMapState, type Raw } from '../src/adapters/claude-sdk/map.js';
import { TaskList } from '../src/adapters/claude-sdk/tasks.js';
import { picturesOf } from '../src/pictures.js';

const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
let n = 0;

/** One tool call and its result, as the SDK sends them. */
function call(state: ReturnType<typeof newMapState>, name: string, input: Raw, content: unknown, over: Raw = {}) {
  const id = `toolu_${++n}`;
  const parent = over.parent_tool_use_id ? { parent_tool_use_id: over.parent_tool_use_id } : {};
  const start = mapRaw(state, { type: 'assistant', message: { id: `m${n}`, content: [{ type: 'tool_use', id, name, input }] }, ...parent });
  const end = mapRaw(state, { type: 'user', message: { content: [{ type: 'tool_result', tool_use_id: id, content, is_error: over.is_error }] }, ...over });
  return [...start, ...end];
}
const lists = (events: Raw[]) => events.filter((e) => e.kind === 'plan').map((e) => e.items.map((i: Raw) => `${i.id} ${i.content}: ${i.status}`));
const created = (id: number, subject: string) => `Task #${id} created successfully: ${subject}`;

describe('the task list of a Claude run', () => {
  it('grows with TaskCreate and follows TaskUpdate', () => {
    const s = newMapState();
    expect(lists(call(s, 'TaskCreate', { subject: 'Read the code', description: 'x' }, created(1, 'Read the code')))).toEqual([['1 Read the code: pending']]);
    call(s, 'TaskCreate', { subject: 'Fix it', description: 'x', activeForm: 'Fixing it' }, [{ type: 'text', text: created(2, 'Fix it') }]);
    expect(lists(call(s, 'TaskUpdate', { taskId: '1', status: 'completed' }, 'Updated task #1 status'))).toEqual([['1 Read the code: completed', '2 Fix it: pending']]);
    const [list] = call(s, 'TaskUpdate', { taskId: '2', status: 'in_progress' }, 'Updated task #2 status').filter((e) => e.kind === 'plan') as Raw[];
    expect(list!.items[1]).toEqual({ id: '2', content: 'Fix it', status: 'in_progress', active: 'Fixing it' });
  });

  it('takes the id from the structured result when there is one', () => {
    const ev = call(newMapState(), 'TaskCreate', { subject: 'A' }, 'created', { tool_use_result: { task: { id: '7', subject: 'A' } } });
    expect(lists(ev)).toEqual([['7 A: pending']]);
  });

  it('drops a deleted task and ignores a call that changed nothing', () => {
    const s = newMapState();
    call(s, 'TaskCreate', { subject: 'A' }, created(1, 'A'));
    call(s, 'TaskCreate', { subject: 'B' }, created(2, 'B'));
    expect(lists(call(s, 'TaskUpdate', { taskId: '1', status: 'deleted' }, 'Updated task #1 deleted'))).toEqual([['2 B: pending']]);
    expect(lists(call(s, 'TaskUpdate', { taskId: '2', description: 'more words' }, 'Updated task #2 description'))).toEqual([]);
    expect(lists(call(s, 'TaskUpdate', { taskId: '9', status: 'completed' }, 'Updated task #9 status'))).toEqual([]);
  });

  it('does not count a failed or refused call, nor the list of a delegate', () => {
    const s = newMapState();
    expect(lists(call(s, 'TaskCreate', { subject: 'A' }, 'no', { is_error: true }))).toEqual([]);
    expect(lists(call(s, 'TaskCreate', { subject: 'A' }, created(1, 'A'), { parent_tool_use_id: 'toolu_parent' }))).toEqual([]);
  });

  it('starts over when new tasks come after everything was done', () => {
    const s = newMapState();
    call(s, 'TaskCreate', { subject: 'Old' }, created(1, 'Old'));
    call(s, 'TaskUpdate', { taskId: '1', status: 'completed' }, 'Updated task #1 status');
    expect(lists(call(s, 'TaskCreate', { subject: 'New' }, created(2, 'New')))).toEqual([['2 New: pending']]);
  });

  it('goes on with the list of the session it resumes', () => {
    const s = newMapState({ tasks: new TaskList([{ id: '1', content: 'Read', status: 'completed' }, { id: '2', content: 'Fix', status: 'pending' }, { content: 'no id', status: 'pending' }]) });
    expect(lists(call(s, 'TaskUpdate', { taskId: '2', status: 'in_progress' }, 'Updated task #2 status'))).toEqual([['1 Read: completed', '2 Fix: in_progress']]);
  });

  it('never shows a secret of a task', () => {
    const ev = call(newMapState(), 'TaskCreate', { subject: 'Use sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' }, created(1, 'x'));
    expect(JSON.stringify(ev.filter((e) => e.kind === 'plan'))).not.toContain('sk-ant-api03-AAAA');
  });
});

describe('the pictures of a tool result', () => {
  const claude = { type: 'image', source: { type: 'base64', media_type: 'image/png', data: PNG } };
  const mcp = { type: 'image', mimeType: 'image/webp', data: PNG };

  it('travel next to the result, with the name of the file that was read', () => {
    const [, result] = call(newMapState(), 'Read', { file_path: '/repo/out/home.png' }, [claude]) as Raw[];
    expect(result).toMatchObject({ kind: 'tool.result', status: 'ok', output: '[image]', blobs: [{ mime: 'image/png', name: 'home.png', data: PNG }] });
  });

  it('leave a result without pictures exactly as it was', () => {
    const [, result] = call(newMapState(), 'Read', { file_path: '/a.ts' }, 'text') as Raw[];
    expect(result).not.toHaveProperty('blobs');
  });

  it('are read in both spellings; other types, links and oversized data are not', () => {
    expect(picturesOf([claude, { type: 'text', text: 'x' }, mcp], '/a.png')).toEqual([{ mime: 'image/png', data: PNG }, { mime: 'image/webp', data: PNG }]);
    expect(picturesOf([{ type: 'image', mimeType: 'image/svg+xml', data: PNG }, { type: 'image', source: { type: 'url', url: 'https://x/y.png' } }, { type: 'image', mimeType: 'image/png', data: 'A'.repeat(7_000_000) }])).toEqual([]);
    expect(picturesOf('text')).toEqual([]);
    expect(picturesOf(Array.from({ length: 30 }, () => mcp))).toHaveLength(12);
  });

  it('come from an ACP agent as well', () => {
    const st = acpState();
    mapUpdate(st, { sessionUpdate: 'tool_call', toolCallId: 't', title: 'shot', kind: 'other', status: 'pending' });
    const [ev] = mapUpdate(st, { sessionUpdate: 'tool_call_update', toolCallId: 't', status: 'completed', content: [{ type: 'content', content: { type: 'image', mimeType: 'image/png', data: PNG } }] }) as Raw[];
    expect(ev).toMatchObject({ kind: 'tool.result', output: '[image]', blobs: [{ mime: 'image/png', data: PNG }] });
  });
});
