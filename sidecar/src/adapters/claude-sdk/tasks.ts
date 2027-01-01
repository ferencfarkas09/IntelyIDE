// The run's task list, put together from Claude's task tools. The CLI has no message that carries the whole list (TodoWrite did, and
// current models no longer get it): `TaskCreate` adds one task and only its RESULT tells the id, `TaskUpdate` names a task by that id.
// So the list is kept here and goes out whole, as the same `plan` event the other providers send.
import { redact } from '../../redact.js';
import type { PlanItem } from '../../types.js';

type Raw = Record<string, any>;

const DONE = 'completed';
const text = (v: unknown): string | undefined => (typeof v === 'string' && v.trim() ? redact(v.trim()).slice(0, 500) : undefined);

export class TaskList {
  private items: PlanItem[];

  /** `seed`: the list the run showed last, for a resumed session: its updates name tasks this process never saw being created. */
  constructor(seed: readonly PlanItem[] = []) { this.items = seed.filter((i) => i.id).map((i) => ({ ...i })); }

  /** Folds one successful call in. Returns the list to show, or undefined when the call changed nothing in it. */
  apply(tool: string, input: Raw, output: string, structured?: unknown): PlanItem[] | undefined {
    if (tool === 'TaskCreate') return this.create(input, output, structured);
    if (tool === 'TaskUpdate') return this.update(input);
    return undefined;
  }

  private create(input: Raw, output: string, structured: unknown): PlanItem[] | undefined {
    const told = (structured as Raw | undefined)?.task?.id;
    const id = typeof told === 'string' || typeof told === 'number' ? String(told) : /#(\d+)/.exec(output)?.[1];
    const content = text(input.subject);
    if (!id || !content || this.items.some((i) => i.id === id)) return undefined;
    // everything before is done: these tasks belong to a new request, the list starts over
    if (this.items.length && this.items.every((i) => i.status === DONE)) this.items = [];
    const active = text(input.activeForm);
    this.items.push({ id, content, status: 'pending', ...(active ? { active } : {}) });
    return this.snapshot();
  }

  private update(input: Raw): PlanItem[] | undefined {
    const at = this.items.findIndex((i) => i.id === String(input.taskId));
    if (at < 0) return undefined;
    const before = this.items[at]!;
    if (input.status === 'deleted') {
      this.items.splice(at, 1);
      return this.snapshot();
    }
    const next: PlanItem = { ...before, content: text(input.subject) ?? before.content, status: typeof input.status === 'string' ? input.status : before.status };
    const active = text(input.activeForm);
    if (active) next.active = active;
    if (next.content === before.content && next.status === before.status && next.active === before.active) return undefined;
    this.items[at] = next;
    return this.snapshot();
  }

  private snapshot(): PlanItem[] { return this.items.map((i) => ({ ...i })); }
}
