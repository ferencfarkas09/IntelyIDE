// Review comments: local notes by section, kept in memory, sent only as ONE revision message through the card's own
// deny-with-note answer. Typed by the person; the plan text is never put back as an instruction.
export interface PlanComment {
  id: number;
  section: string;
  text: string;
}

export const MAX_COMMENTS = 50;
export const MAX_COMMENT_CHARS = 2000;
export const MAX_REVISION_BYTES = 8 * 1024;
// eslint-disable-next-line no-control-regex
const CONTROLS = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/gu;
const oneLine = (s: string) => s.replace(CONTROLS, "").replace(/\s+/g, " ").trim();

const encoder = new TextEncoder();
const bytes = (s: string) => encoder.encode(s).length;

/** Cuts at a character boundary so the result stays within `max` bytes (the ellipsis included). */
function cut(s: string, max: number): string {
  let used = 0;
  let out = "";
  for (const ch of s) {
    const n = bytes(ch);
    if (used + n > max - 3) break;
    used += n;
    out += ch;
  }
  return `${out}…`;
}

export function buildRevision(comments: readonly PlanComment[]): string {
  const bySection = new Map<string, string[]>();
  for (const c of comments.slice(0, MAX_COMMENTS)) {
    const text = oneLine(c.text).slice(0, MAX_COMMENT_CHARS);
    if (!text) continue;
    const key = oneLine(c.section) || "Plan";
    bySection.set(key, [...(bySection.get(key) ?? []), text]);
  }
  let out = "Revise the plan. Comments by section:\n";
  for (const [section, texts] of bySection) out += `\n## ${section}\n${texts.map((x) => `- ${x}`).join("\n")}\n`;
  return bytes(out) > MAX_REVISION_BYTES ? cut(out, MAX_REVISION_BYTES) : out.trimEnd();
}
