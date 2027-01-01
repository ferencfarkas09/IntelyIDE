// "Let this run use my Chrome / my Terminal" (docs/design-use-my-computer.md). The sidecar only CLASSIFIES here: it tells the broker the facts
// it knows about a call (the epoch the session started under, the page a call acts on, the code or the text) and Rust decides. Nothing in
// this file grants anything, and a field of a tool input that looks like a grant (`grant`, `allow`, `computer`, ...) is never read.
//
// * Chrome: the pinned CLI starts the Claude in Chrome bridge itself with `--chrome` (`extraArgs {chrome: null}`); its tools arrive as
//   `mcp__claude-in-chrome__*`. The IDE only needs to (1) pass the flag when the run's switch is on AND the login is a claude.ai
//   subscription, (2) allow exactly that server name in the isolation check, (3) tell Rust which page a call acts on.
// * Terminal: an in-process MCP server `intely-terminal` whose tools type into a visible terminal tab that the HOST owns (`terminal/*`
//   RPC); the host judges the text again right before it types (one plain line, idle shell) and reads the shell state itself.
import { redact } from '../../redact.js';
import type { ComputerCall, ComputerSub, EventSink } from '../../types.js';

export const CHROME_SERVER = 'claude-in-chrome';
export const TERMINAL_SERVER = 'intely-terminal';
export const TERM_RUN_TOOL = 'terminal_run';
export const TERM_READ_TOOL = 'terminal_read';
export const TERM_INTERRUPT_TOOL = 'terminal_interrupt';
export const TERM_TEXT_MAX = 4096;
/** The most lines a read returns. */
export const TERM_READ_LINES = 200;

/** Tools whose input carries the URL they act on. */
const URL_TOOLS = new Set(['navigate', 'tabs_create_mcp']);
/** Tools that name a tab (`tabId`) and act on the page it holds. */
const TAB_TOOLS = new Set(['computer', 'form_input', 'javascript_tool', 'read_page', 'get_page_text', 'find', 'read_console_messages', 'read_network_requests', 'file_upload', 'upload_image', 'gif_creator']);
/** A field name that looks like a password, one-time code or card field. */
const SENSITIVE_FIELD = /pass(word|wd|phrase)?|pwd|otp|2fa|totp|cvv|cvc|card[-_ ]?(number|no)|ccnum|secret|pin\b/i;

type In = Record<string, unknown>;
const asIn = (v: unknown): In => (v && typeof v === 'object' && !Array.isArray(v) ? (v as In) : {});
const str = (v: unknown): string | undefined => (typeof v === 'string' && v ? v : undefined);
const tabKey = (v: unknown): string | undefined => (typeof v === 'number' || typeof v === 'string' ? String(v) : undefined);

/** What a session knows about computer use: the epoch the host stamped on it, and what is switched on. */
export interface ComputerCtx {
  readonly epoch: number;
  readonly chrome: boolean;
  readonly terminal: boolean;
  readonly tabs: TabTracker;
}

/** Strips a URL to `scheme://host[:port]/path` (no query, no fragment: they can hold tokens). */
export function scrubUrl(u: string): string {
  const cut = u.search(/[?#]/);
  return (cut < 0 ? u : u.slice(0, cut)).slice(0, 300);
}

/**
 * tabId -> the last page address the IDE saw for that tab, learned from the results of tools that name one (`tabs_context_mcp`, `navigate`,
 * `read_page`, ...). A click that navigates changes the page without a result that says so, so an entry older than the last act on that tab is
 * `stale` and the call is sent with NO origin (Rust then asks the once-only "unknown page" card). Memory only, never logged.
 */
export class TabTracker {
  private urls = new Map<string, { url: string; stale: boolean }>();
  /** The tab a tool that carries no `tabId` acts on (the last one the agent named). */
  private last?: string;

  originOf(tab: string | undefined): string | undefined {
    const e = tab !== undefined ? this.urls.get(tab) : undefined;
    return e && !e.stale ? e.url : undefined;
  }

  /** A call that can change the page of a tab (a click, a key, a form fill, a script): its address is not known until it is read again. */
  noteAct(tool: string, tab: string | undefined): void {
    if (tab === undefined) return;
    if (['computer', 'form_input', 'javascript_tool'].includes(tool)) {
      const e = this.urls.get(tab);
      if (e) e.stale = true;
    }
  }

  set(tab: string, url: string): void {
    this.urls.set(tab, { url: scrubUrl(url), stale: false });
    this.last = tab;
    if (this.urls.size > 256) this.urls.delete(this.urls.keys().next().value as string);
  }

  /** The tab a call without a `tabId` acts on. */
  get lastTab(): string | undefined { return this.last; }

  forget(): void { this.urls.clear(); this.last = undefined; }

  /**
   * Learns addresses from the text of a tool result. Only the shapes the extension is known to print are read (a JSON object or array with a
   * `tabId` and a `url`, and a `url` field of a `navigate` result); nothing else of the page is kept.
   */
  learn(tool: string, input: unknown, resultText: string): void {
    const i = asIn(input);
    const tab = tabKey(i.tabId);
    const found: { tab?: string; url: string }[] = [];
    const visit = (v: unknown, depth: number): void => {
      if (depth > 4 || v === null || typeof v !== 'object') return;
      if (Array.isArray(v)) { for (const x of v.slice(0, 100)) visit(x, depth + 1); return; }
      const o = v as In;
      const url = str(o.url);
      const id = tabKey(o.tabId ?? o.id);
      if (url && /^[a-z][a-z0-9+.-]*:/i.test(url)) found.push({ ...(id !== undefined ? { tab: id } : {}), url });
      for (const k of ['tabs', 'availableTabs', 'tabContext', 'result']) visit(o[k], depth + 1);
    };
    let parsed: unknown;
    try { parsed = JSON.parse(resultText); } catch { parsed = undefined; }
    if (parsed !== undefined) visit(parsed, 0);
    for (const f of found) {
      const t = f.tab ?? tab;
      if (t !== undefined) this.set(t, f.url);
    }
    // `navigate` names the address it went to in its own input, and says nothing else a parser could trust: take the input's URL
    if (tool === 'navigate' && tab !== undefined) {
      const url = str(i.url);
      if (url && /^https?:\/\//i.test(url) && !found.length) this.set(tab, url);
    }
  }
}

/** The facts of one browser action for the broker. The model's input is read for what it names, never for a verdict. */
function chromeSub(tool: string, input: unknown, ctx: ComputerCtx): ComputerSub {
  const i = asIn(input);
  const tab = tabKey(i.tabId) ?? (TAB_TOOLS.has(tool) ? ctx.tabs.lastTab : undefined);
  const url = URL_TOOLS.has(tool) ? str(i.url) : undefined;
  const origin = url ?? (TAB_TOOLS.has(tool) ? ctx.tabs.originOf(tab) : undefined);
  const textRaw = tool === 'javascript_tool' ? (str(i.code) ?? str(i.script) ?? str(i.text) ?? str(i.javascript)) : tool === 'form_input' ? str(i.value) : tool === 'computer' ? str(i.text) : undefined;
  const path = tool === 'file_upload' ? (str(i.path) ?? str(i.file_path) ?? (Array.isArray(i.paths) ? str(i.paths[0]) : undefined)) : tool === 'upload_image' ? (str(i.path) ?? str(i.file_path) ?? str(i.filePath)) : undefined;
  const fieldHint = [i.ref, i.name, i.label, i.field, i.description, i.selector].filter((x): x is string => typeof x === 'string').join(' ');
  const sensitiveField = (tool === 'form_input' || (tool === 'computer' && typeof i.text === 'string')) && SENSITIVE_FIELD.test(fieldHint);
  return { tool, ...(origin ? { origin } : {}), ...(textRaw ? { text: textRaw.slice(0, 8000) } : {}), ...(path ? { path } : {}), ...(sensitiveField ? { sensitiveField: true } : {}) };
}

/** `browser_batch` carries its actions in `actions` (or `batch` / `steps`): each is judged as its own call; nothing found = not splittable. */
function batchOf(input: unknown, ctx: ComputerCtx): ComputerSub[] {
  const i = asIn(input);
  const list = [i.actions, i.batch, i.steps, i.calls].find(Array.isArray) as unknown[] | undefined;
  if (!list) return [];
  const out: ComputerSub[] = [];
  for (const a of list.slice(0, 40)) {
    const o = asIn(a);
    const tool = str(o.tool) ?? str(o.name) ?? str(o.action);
    if (!tool) return [];
    out.push(chromeSub(tool.replace(/^mcp__claude-in-chrome__/, ''), o.input ?? o.params ?? o.arguments ?? o, ctx));
  }
  return out;
}

/** The `computer` facts of a call of the Chrome or terminal server, or undefined for any other tool. */
export function computerCall(server: string, tool: string, input: unknown, ctx: ComputerCtx | undefined): ComputerCall | undefined {
  if (!ctx || (server !== CHROME_SERVER && server !== TERMINAL_SERVER)) return undefined;
  const base = { epoch: ctx.epoch };
  if (server === TERMINAL_SERVER) {
    const text = tool === TERM_RUN_TOOL ? str(asIn(input).command) : undefined;
    return { ...base, ...(text !== undefined ? { text: text.slice(0, TERM_TEXT_MAX + 1) } : {}) };
  }
  if (tool === 'browser_batch') return { ...base, batch: batchOf(input, ctx) };
  const sub = chromeSub(tool, input, ctx);
  const { tool: _t, ...rest } = sub;
  return { ...base, ...rest };
}

/** Called for every tool call the gate judges: the tab bookkeeping that a call causes (a click makes the page's address unknown). */
export function noteChromeCall(tool: string, input: unknown, ctx: ComputerCtx | undefined): void {
  if (!ctx) return;
  const i = asIn(input);
  ctx.tabs.noteAct(tool, tabKey(i.tabId) ?? ctx.tabs.lastTab);
}

// ---------- the terminal's in-process MCP server ----------

export const TERM_RUN_DESCRIPTION =
  'Type ONE plain command line into the visible "Agent terminal" tab of the IDE and press Enter (no second line, no control or escape characters, at most 4 KiB). '
  + 'The command is judged by the same rules as a Bash call, the person can watch and stop it, and nothing is typed while a program other than an idle shell is in the foreground (ssh, sudo, an editor, a REPL, a password prompt). '
  + 'It returns the new output, redacted. Prefer the Bash tool for commands that need no terminal.';
export const TERM_READ_DESCRIPTION = 'Read the last lines of the visible Agent terminal (redacted, at most 200 lines). Reads only; types nothing.';
export const TERM_INTERRUPT_DESCRIPTION = 'Send Ctrl-C to the Agent terminal to stop what is running in it. Nothing else can be sent as a key.';

/** What the host answers. Only these fields are ever read. */
export interface TerminalHostApi {
  run(agentId: string, epoch: number, text: string): Promise<unknown>;
  read(agentId: string, epoch: number, lines: number): Promise<unknown>;
  interrupt(agentId: string, epoch: number): Promise<unknown>;
}

interface Zod {
  string(): { min(n: number): ReturnType<Zod['string']>; max(n: number): ReturnType<Zod['string']>; describe(s: string): ReturnType<Zod['string']> };
  number(): { int(): ReturnType<Zod['number']>; min(n: number): ReturnType<Zod['number']>; max(n: number): ReturnType<Zod['number']>; optional(): unknown; describe(s: string): ReturnType<Zod['number']> };
}

export function terminalShapes(z: Zod): { run: Record<string, unknown>; read: Record<string, unknown>; interrupt: Record<string, never> } {
  return {
    run: { command: z.string().min(1).max(TERM_TEXT_MAX).describe('One plain command line, no newline inside') },
    read: { lines: z.number().int().min(1).max(TERM_READ_LINES).optional() },
    interrupt: {},
  };
}

type Content = { content: { type: 'text'; text: string }[]; isError?: boolean };
const reply = (value: unknown, isError = false): Content => ({ content: [{ type: 'text', text: JSON.stringify(value) }], ...(isError ? { isError: true } : {}) });
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === 'object' ? (v as Record<string, unknown>) : {});

/** The handlers, separate from the SDK so a test can call them. The policy has judged the call already; the host judges it again at the pty. */
export function terminalHandlers(deps: { agentId: string; epoch: number; host: TerminalHostApi; sink: EventSink }) {
  const fail = (e: unknown): Content => reply({ status: 'refused', reason: redact(e instanceof Error ? e.message : String(e)) }, true);
  const wrap = async (call: () => Promise<unknown>): Promise<Content> => {
    try {
      const r = obj(await call());
      if (r.status === 'refused' || r.error) return reply({ status: 'refused', reason: redact(String(r.reason ?? r.detail ?? r.error ?? 'refused')) }, true);
      return reply({ status: String(r.status ?? 'ok'), ...(typeof r.output === 'string' ? { output: redact(r.output).slice(0, 40_000) } : {}), ...(typeof r.idle === 'boolean' ? { idle: r.idle } : {}) });
    } catch (e) { return fail(e); }
  };
  return {
    run: (a: { command: string }) => wrap(() => deps.host.run(deps.agentId, deps.epoch, a.command)),
    read: (a: { lines?: number }) => wrap(() => deps.host.read(deps.agentId, deps.epoch, Math.min(TERM_READ_LINES, Math.max(1, a.lines ?? 60)))),
    interrupt: () => wrap(() => deps.host.interrupt(deps.agentId, deps.epoch)),
  };
}
