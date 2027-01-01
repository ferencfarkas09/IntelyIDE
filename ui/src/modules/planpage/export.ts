// Export of a plan as a local file: Markdown (the text as it is, plus the person's comments if asked) or a standalone HTML
// page built from the sanitised output with inline CSS only, no script and no external reference. A UI-only action: no agent tool
// maps to it, and the file name is fixed here, never taken from the plan.
import { renderMarkdown } from "../../components/chat/mdRender";
import { renderDiagram } from "./diagram";
import { parsePlan, type Block } from "./sections";
import type { PlanComment } from "./comments";
import { stripClasses } from "./render";

const esc = (s: string): string => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

export function exportMarkdown(text: string, comments: readonly PlanComment[] = []): string {
  if (!comments.length) return text;
  const lines = comments.map((c) => `- **${c.section.replace(/[*_`]/g, "")}**: ${c.text.replace(/\s+/g, " ").trim()}`);
  return `${text.replace(/\s+$/, "")}\n\n## Review comments\n\n${lines.join("\n")}\n`;
}

const CSS = `
:root{color-scheme:light dark}
body{margin:0;padding:32px 20px;font:15px/1.55 system-ui,-apple-system,"Segoe UI",sans-serif;color:#1c1d21;background:#fff}
main{max-width:65ch;margin:0 auto}
h1,h2,h3,h4{line-height:1.25;margin:1.6em 0 .5em}h1{font-size:1.7em}h2{font-size:1.3em}h3{font-size:1.1em}
pre{overflow:auto;padding:12px;background:#f3f4f6;border-radius:6px}code{font:13px ui-monospace,Menlo,monospace}
table{border-collapse:collapse}th,td{border:1px solid #c9ccd3;padding:4px 8px;text-align:left}
blockquote{margin:1em 0;padding-left:12px;border-left:3px solid #c9ccd3;color:#555}
.md-link{text-decoration:underline}.meta{color:#666;font-size:13px}
svg.pp-diagram{max-width:100%;height:auto}.pp-shape{fill:#f3f4f6;stroke:#6b7280;stroke-width:1.2}.pp-label{fill:#1c1d21;font:13px system-ui,sans-serif}
.pp-edge{stroke:#6b7280;stroke-width:1.4;fill:none}.pp-edge--dotted{stroke-dasharray:4 4}.pp-edge--thick{stroke-width:2.8}.pp-arrow{fill:#6b7280}
.pp-edge-label{fill:#444;font:12px system-ui,sans-serif;paint-order:stroke;stroke:#fff;stroke-width:4px}
@media (prefers-color-scheme:dark){body{color:#e8e9ec;background:#131417}pre{background:#1a1b1f}th,td{border-color:#3a3c42}
.pp-shape{fill:#1a1b1f;stroke:#8b909a}.pp-label{fill:#e8e9ec}.pp-edge{stroke:#8b909a}.pp-arrow{fill:#8b909a}.pp-edge-label{fill:#c9ccd3;stroke:#131417}}
`;

function blockHtml(b: Block): string {
  if (b.kind === "md") return htmlOf(b.raw);
  if (b.kind === "steps") return `<ul>${b.items.map((i) => `<li>${esc(i.checked ? "[x]" : "[ ]")} ${esc(i.text)}</li>`).join("")}</ul>`;
  const d = renderDiagram(b.source, { title: "Diagram" });
  if (d.ok) return d.svg.outerHTML;
  return `<pre><code>${esc(b.source)}</code></pre>`;
}

/** Sanitised HTML with the link targets written out as visible text: nothing in the file refers to anything else. */
function htmlOf(raw: string): string {
  const tpl = document.createElement("template");
  tpl.innerHTML = renderMarkdown(raw);
  stripClasses(tpl.content);
  for (const span of tpl.content.querySelectorAll("span.md-link")) {
    const href = span.getAttribute("title");
    span.removeAttribute("title");
    if (href) span.append(` (${href})`);
  }
  for (const e of tpl.content.querySelectorAll("[title]")) e.removeAttribute("title");
  return tpl.innerHTML;
}

export function exportHtml(text: string, opts: { title: string; comments?: readonly PlanComment[] }): string {
  const plan = parsePlan(text);
  const body: string[] = [];
  if (plan.title) body.push(`<h1>${esc(plan.title)}</h1>`);
  for (const b of plan.lead) body.push(blockHtml(b));
  for (const s of plan.sections) {
    body.push(`<h${s.depth}>${esc(s.title)}</h${s.depth}>`);
    for (const b of s.blocks) body.push(blockHtml(b));
  }
  if (opts.comments?.length) {
    body.push("<h2>Review comments</h2><ul>");
    for (const c of opts.comments) body.push(`<li><strong>${esc(c.section)}</strong>: ${esc(c.text)}</li>`);
    body.push("</ul>");
  }
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(opts.title)}</title>
<style>${CSS}</style></head>
<body><main>
${body.join("\n")}
</main></body></html>
`;
}

/** Offers the text as a file through the webview's own download. The name is fixed: it never comes from the plan. */
export function downloadText(name: "plan.md" | "plan.html", mime: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: `${mime};charset=utf-8` }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 4000);
}
