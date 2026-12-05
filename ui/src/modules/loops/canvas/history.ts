// The undo/redo command stack. A command is a labelled before/after pair of immutable loops (cheap: untouched nodes are
// shared between the two) plus the selection to restore. `coalesceKey` merges consecutive commands of one gesture
// (typing in a field, nudging with the keyboard) into one undo step.
import type { LoopDef } from "../../../bindings/loops";

export interface Selection {
  nodes: string[];
  edges: string[];
}
export interface Command {
  label: string;
  before: LoopDef;
  after: LoopDef;
  selBefore: Selection;
  selAfter: Selection;
  key?: string;
}

export class History {
  private past: Command[] = [];
  private future: Command[] = [];
  constructor(private readonly limit = 200) {}

  get canUndo(): boolean {
    return this.past.length > 0;
  }
  get canRedo(): boolean {
    return this.future.length > 0;
  }
  get undoLabel(): string | undefined {
    return this.past[this.past.length - 1]?.label;
  }
  get redoLabel(): string | undefined {
    return this.future[this.future.length - 1]?.label;
  }
  get size(): number {
    return this.past.length;
  }

  push(cmd: Command): void {
    if (cmd.before === cmd.after) return;
    const top = this.past[this.past.length - 1];
    if (top && cmd.key && top.key === cmd.key && top.after === cmd.before) {
      this.past[this.past.length - 1] = { ...top, after: cmd.after, selAfter: cmd.selAfter };
    } else {
      this.past.push(cmd);
      if (this.past.length > this.limit) this.past.shift();
    }
    this.future = [];
  }

  undo(): Command | null {
    const c = this.past.pop();
    if (!c) return null;
    this.future.push(c);
    return c;
  }

  redo(): Command | null {
    const c = this.future.pop();
    if (!c) return null;
    this.past.push(c);
    return c;
  }

  clear(): void {
    this.past = [];
    this.future = [];
  }
}
