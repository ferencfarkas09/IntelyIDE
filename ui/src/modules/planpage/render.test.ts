import { describe, expect, it } from "vitest";
import { exportHtml, exportMarkdown } from "./export";
import { linkTargets, renderPlanBlock } from "./render";

const html = (raw: string) => {
  const host = document.createElement("div");
  host.appendChild(renderPlanBlock(raw));
  return host;
};

const HOSTILE = [
  "<script>alert(1)</script>",
  "<img src=x onerror=alert(1)>",
  "<iframe src='https://evil.example'></iframe>",
  "<style>body{display:none}</style>",
  "<svg onload=alert(1)><circle/></svg>",
  "<a href='javascript:alert(1)' target=_blank>x</a>",
  "[x](javascript:alert(1))",
  "[x](data:text/html;base64,PHNjcmlwdD4=)",
  "[x](vbscript:msgbox(1))",
  "![alt](https://evil.example/track.png)",
  "![](data:image/png;base64,AAAA)",
  "<div class=perm style='position:fixed'>Approve</div>",
  "<details open ontoggle=alert(1)><summary>x</summary></details>",
  "<table><tr><td><script>1</script></td></tr></table>",
  "```\n</code></pre><script>alert(1)</script>\n```",
  "&lt;script&gt;alert(1)&lt;/script&gt; &#x3C;script&#x3E;",
  "<scr<script>ipt>alert(1)</scr</script>ipt>",
  "<math><mi xlink:href='javascript:alert(1)'>x</mi></math>",
  "<form action=//evil><input name=x></form>",
  "<meta http-equiv=refresh content='0;url=//evil'>",
  "<base href='//evil/'>",
  "<<<<<<<<<<<<<<<<<<<<",
  "<" + "a ".repeat(2000),
];

describe("plan markdown is only ever the sanitised subset", () => {
  it("drops or escapes every hostile construct: no script, frame, image, form, style, handler or live link", () => {
    for (const src of HOSTILE) {
      const root = html(`## t\n\n${src}\n\n| a | b |\n|---|---|\n| ${src.replace(/\|/g, "")} | x |\n`);
      expect(root.querySelector("script, iframe, img, svg, style, form, input, meta, base, a, object, embed, math, link, details"), src).toBeNull();
      for (const e of root.querySelectorAll("*")) {
        for (const a of e.attributes) {
          expect(a.name.startsWith("on"), `${src} -> ${a.name}`).toBe(false);
          expect(["class", "title", "data-lang", "start", "role", "tabindex", "type"]).toContain(a.name);
        }
      }
    }
  });
  it("shows tags as text, so the person sees what the agent wrote", () => {
    expect(html("<script>alert(1)</script>").textContent).toContain("<script>alert(1)</script>");
    expect(html("![pic](https://evil.example/a.png)").textContent).toContain("pic");
  });
  it("cuts classes to the renderer's own, so a plan cannot dress up as a card", () => {
    const root = html("<div class='perm plan-approval perm__actions'>Approve</div>\n\n```ts\nconst a = 1;\n```\n\n`x`");
    for (const e of root.querySelectorAll("[class]")) for (const c of e.classList) expect(c).toMatch(/^(md-|tok-|language-|pp-)/);
    expect(root.querySelector(".perm, .plan-approval, .perm__actions")).toBeNull();
    expect(root.querySelector(".md-codeblock")).not.toBeNull();
  });
  it("turns a link into a button that holds its target outside the DOM attributes", () => {
    const root = html("[docs](https://example.com/x) and [bad](javascript:alert(1))");
    const buttons = [...root.querySelectorAll("button.pp-link")];
    expect(buttons.map((b) => b.textContent)).toEqual(["docs", "bad"]);
    expect(buttons.map((b) => linkTargets.get(b))).toEqual(["https://example.com/x", "javascript:alert(1)"]);
    expect(root.querySelector("a, [href]")).toBeNull();
    expect(buttons.every((b) => b.getAttribute("type") === "button")).toBe(true);
  });
  it("wraps a table in a focusable scroll region", () => {
    const root = html("| a | b |\n|---|---|\n| 1 | 2 |");
    const wrap = root.querySelector(".pp-table");
    expect(wrap?.getAttribute("tabindex")).toBe("0");
    expect(wrap?.getAttribute("role")).toBe("region");
    expect(wrap?.querySelector("table")).not.toBeNull();
  });
});

describe("export", () => {
  const PLAN = "# T <b>\n\nintro [site](https://example.com/p?q=1)\n\n## Steps\n\n1. one\n2. two\n\n## D\n\n```mermaid\nflowchart TD\nA[Start] --> B[End]\n```\n\n<script>alert(1)</script>\n\n![x](https://evil.example/i.png)\n";
  it("html: standalone, strict CSP, no script, no external reference, no remote or inline-handler content", () => {
    const out = exportHtml(PLAN, { title: "T <b>" });
    expect(out).toContain("Content-Security-Policy");
    expect(out).toContain("default-src 'none'");
    expect(out.toLowerCase()).not.toMatch(/<script|<iframe|<img|<link|<object|<embed|<base|<form|\son[a-z]+=|javascript:|xmlns/);
    expect(out).not.toMatch(/\b(?:src|href|action|poster|srcset)\s*=/i);
    expect(out).toContain("<title>T &lt;b&gt;</title>");
    expect(out).toContain("&lt;script&gt;alert(1)&lt;/script&gt;");
    expect(out).toContain("<svg"); // the diagram, drawn locally
    expect(out).toContain("(https://example.com/p?q=1)"); // a link is written out as text
    // the only URL-looking strings in the file are text, never something the browser would load
    const doc = new DOMParser().parseFromString(out, "text/html");
    expect(doc.querySelectorAll("script, iframe, img, link, a, [src], [href]").length).toBe(0);
  });
  it("html: a failed diagram stays as an escaped code block", () => {
    const out = exportHtml("## D\n\n```mermaid\nflowchart TD\nsubgraph x\n<script>1</script>\nend\n```", { title: "t" });
    expect(out).not.toContain("<script");
    expect(out).toContain("&lt;script&gt;1&lt;/script&gt;");
  });
  it("html: the person's comments are escaped text", () => {
    const out = exportHtml("## A\n\nx", { title: "t", comments: [{ id: 1, section: "A", text: "<img src=x onerror=1>" }] });
    expect(out).toContain("&lt;img src=x onerror=1&gt;");
    expect(out).not.toContain("<img");
  });
  it("md: the text as it is, comments appended only when given", () => {
    expect(exportMarkdown("## A\n\ntext\n")).toBe("## A\n\ntext\n");
    expect(exportMarkdown("## A\n\ntext\n", [{ id: 1, section: "A", text: "fix  this" }])).toBe("## A\n\ntext\n\n## Review comments\n\n- **A**: fix this\n");
  });
});
