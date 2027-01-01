// The file pattern of a search call. ripgrep refuses a brace group inside another one ("nested alternate groups are not allowed"), and the
// model writes such patterns often: `{admin/src,app/{src,helpers}}/**/*.{js,ts}`. The same set of files has a spelling with one level,
// `{admin/src,app/src,app/helpers}/**/*.{js,ts}`, so the gate hands that one on and the search runs instead of failing.

/** More alternatives than this in one group: the pattern is left as it is (ripgrep then says what is wrong with it). */
const MAX_ALTERNATIVES = 256;
/** Groups inside groups deeper than this: left as it is too (nobody writes them, and each level is a call on the stack). */
const MAX_DEPTH = 20;

/** The end of a backslash escape or of a `[...]` class that starts at `i`, or `i + 1` for any other character; -1 = it never ends. */
function unitEnd(s: string, i: number): number {
  if (s[i] === '\\') return i + 2 <= s.length ? i + 2 : -1;
  if (s[i] !== '[') return i + 1;
  let j = i + 1;
  if (s[j] === '!' || s[j] === '^') j++;
  if (s[j] === ']') j++;
  while (j < s.length && s[j] !== ']') j++;
  return j < s.length ? j + 1 : -1;
}

/** The alternatives of the group that opens at `open`, every inner group multiplied out, and the index after its `}`; `undefined` = not a well-formed group. */
function alternatives(s: string, open: number, depth = 1): { list: string[]; end: number; nested: boolean } | undefined {
  if (depth > MAX_DEPTH) return undefined;
  const list: string[] = [];
  let current = [''];
  let nested = false;
  for (let i = open + 1; i < s.length;) {
    if (s[i] === '}') return { list: [...list, ...current], end: i + 1, nested };
    if (s[i] === ',') {
      list.push(...current);
      current = [''];
      i++;
    } else if (s[i] === '{') {
      const inner = alternatives(s, i, depth + 1);
      if (!inner || current.length * inner.list.length > MAX_ALTERNATIVES) return undefined;
      current = current.flatMap((a) => inner.list.map((b) => a + b));
      nested = true;
      i = inner.end;
    } else {
      const end = unitEnd(s, i);
      if (end < 0) return undefined;
      const unit = s.slice(i, end);
      current = current.map((a) => a + unit);
      i = end;
    }
    if (list.length + current.length > MAX_ALTERNATIVES) return undefined;
  }
  return undefined;
}

/** `glob` with every brace group at one level; the very same string when it has no nested group or is not well formed. */
export function flattenGlob(glob: string): string {
  let out = '';
  let changed = false;
  for (let i = 0; i < glob.length;) {
    if (glob[i] === '{') {
      const g = alternatives(glob, i);
      if (!g) return glob;
      out += g.nested ? `{${g.list.join(',')}}` : glob.slice(i, g.end);
      changed ||= g.nested;
      i = g.end;
    } else {
      const end = unitEnd(glob, i);
      if (end < 0) return glob;
      out += glob.slice(i, end);
      i = end;
    }
  }
  return changed ? out : glob;
}

/** The input of a `Grep` or `Glob` call with a pattern ripgrep can read, or `undefined` when there is nothing to change. Only the pattern of files changes, never the folder or what is searched for. */
export function readableSearch(tool: string, input: unknown): Record<string, unknown> | undefined {
  const key = tool === 'Grep' ? 'glob' : tool === 'Glob' ? 'pattern' : undefined;
  if (!key || !input || typeof input !== 'object') return undefined;
  const was = (input as Record<string, unknown>)[key];
  if (typeof was !== 'string') return undefined;
  const now = flattenGlob(was);
  return now === was ? undefined : { ...(input as Record<string, unknown>), [key]: now };
}
