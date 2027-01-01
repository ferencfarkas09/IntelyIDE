// A markdown block of the plan as DOM. The string always comes from `renderMarkdown` (marked + DOMPurify allow list); this
// adds only what the sanitiser's output cannot hold: classes are cut to an allow list (a plan cannot dress up as a card), and a
// link, which is a `span.md-link`, becomes a button whose target is kept in a WeakMap, not read back from the page.
import { renderMarkdown } from "../../components/chat/mdRender";

const CLASS_OK = /^(?:md-[a-z0-9-]+|tok-[a-z0-9-]+|language-[a-z0-9+#-]+)$/i;
export const linkTargets = new WeakMap<Element, string>();

export function stripClasses(root: ParentNode): void {
  for (const e of root.querySelectorAll("[class]")) {
    const keep = e.getAttribute("class")?.split(/\s+/).filter((c) => CLASS_OK.test(c)) ?? [];
    if (keep.length) e.setAttribute("class", keep.join(" "));
    else e.removeAttribute("class");
  }
}

export function renderPlanBlock(raw: string): DocumentFragment {
  const tpl = document.createElement("template");
  tpl.innerHTML = renderMarkdown(raw);
  const root = tpl.content;
  stripClasses(root);
  for (const span of [...root.querySelectorAll("span.md-link")]) {
    const href = span.getAttribute("title") ?? "";
    const b = document.createElement("button");
    b.type = "button";
    b.className = "md-link pp-link";
    b.append(...span.childNodes);
    linkTargets.set(b, href);
    span.replaceWith(b);
  }
  for (const table of [...root.querySelectorAll("table")]) {
    // a wide table scrolls sideways inside a focusable region; the page never scrolls sideways
    const wrap = document.createElement("div");
    wrap.className = "pp-table";
    wrap.tabIndex = 0;
    wrap.setAttribute("role", "region");
    table.replaceWith(wrap);
    wrap.appendChild(table);
  }
  return root;
}
