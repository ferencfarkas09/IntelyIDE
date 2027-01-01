// Splits plan markdown into a title, sections and blocks with the marked lexer. Nothing here makes HTML: every markdown block
// is later rendered by the one sanitised path (`renderMarkdown`), so a section is just a slice of the agent's own text.
import { Lexer, type Token, type Tokens } from "marked";

export interface StepItem {
  /** Stable within one parsed plan: `step-<n>`. */
  key: string;
  text: string;
  /** The `[x]` of the source. Read-only; the run's own TodoWrite plan is what drives the status. */
  checked: boolean;
}

export type Block = { kind: "md"; raw: string } | { kind: "diagram"; source: string } | { kind: "steps"; items: StepItem[] };

export interface Section {
  id: string;
  /** 2 for `#`/`##`, 3 for `###`. Deeper headings stay inside the body. */
  depth: 2 | 3;
  title: string;
  blocks: Block[];
}

export interface ParsedPlan {
  /** The first `#` heading, if the plan has one. */
  title: string | null;
  /** Text before the first section heading. */
  lead: Block[];
  sections: Section[];
  /** All steps of the plan, in order. */
  steps: StepItem[];
  /** The section cap was reached: the rest sits in the last section. */
  more: boolean;
}

export const MAX_SECTIONS = 200;
const MAX_STEPS = 200;
const DIAGRAM_LANGS = new Set(["mermaid", "flow"]);
const STEPS_TITLE = /^(?:\d+[.)]\s*)?(?:implementation\s+)?(?:steps?|plan|implementation|lépések|terv|megvalósítás|teendők)\s*:?$/iu;

/** The visible text of one line of markdown: emphasis, code ticks and link syntax removed, never HTML. */
export function plainLine(s: string): string {
  return s
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[*_`~]+/g, "")
    .replace(/^\s*\[[ xX]\]\s*/, "")
    .replace(/\s+/g, " ")
    .trim();
}

const headingText = (t: Tokens.Heading): string => plainLine(t.text);

export function parsePlan(text: string): ParsedPlan {
  let tokens: Token[];
  try {
    tokens = new Lexer({ gfm: true, breaks: false }).lex(text);
  } catch {
    tokens = [{ type: "paragraph", raw: text, text, tokens: [] } as Tokens.Paragraph];
  }
  const out: ParsedPlan = { title: null, lead: [], sections: [], steps: [], more: false };
  let current: Block[] = out.lead;
  let inSteps = false;

  const push = (block: Block) => {
    const last = current[current.length - 1];
    if (block.kind === "md" && block.raw.trim() === "" && last?.kind !== "md") return; // blank lines between blocks are not a block
    if (block.kind === "md" && last?.kind === "md") last.raw += block.raw;
    else current.push(block);
  };

  for (const tok of tokens) {
    if (tok.type === "heading") {
      const h = tok as Tokens.Heading;
      if (h.depth === 1 && out.title === null && out.sections.length === 0) {
        out.title = headingText(h) || null;
        continue;
      }
      if (h.depth <= 3) {
        if (out.sections.length >= MAX_SECTIONS) {
          out.more = true;
          push({ kind: "md", raw: tok.raw });
          continue;
        }
        const section: Section = { id: `sec-${out.sections.length}`, depth: h.depth === 3 ? 3 : 2, title: headingText(h) || "—", blocks: [] };
        out.sections.push(section);
        current = section.blocks;
        inSteps = STEPS_TITLE.test(section.title);
        continue;
      }
    }
    if (tok.type === "code") {
      const c = tok as Tokens.Code;
      const lang = (c.lang ?? "").split(/\s/)[0].toLowerCase();
      if (DIAGRAM_LANGS.has(lang)) {
        push({ kind: "diagram", source: c.text });
        continue;
      }
    }
    if (tok.type === "list") {
      const l = tok as Tokens.List;
      const task = l.items.some((i) => i.task);
      if ((task || (l.ordered && inSteps)) && l.items.length > 0 && out.steps.length < MAX_STEPS) {
        const base = out.steps.length;
        const items: StepItem[] = l.items.slice(0, MAX_STEPS - base).map((i, n) => ({ key: `step-${base + n}`, text: plainLine(i.text.split("\n")[0]) || "—", checked: !!i.checked }));
        out.steps.push(...items);
        push({ kind: "steps", items });
        continue;
      }
    }
    push({ kind: "md", raw: tok.raw });
  }
  return out;
}
