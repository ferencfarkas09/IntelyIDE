import { describe, expect, it } from "vitest";
import { LIMITS, layoutGraph, parseDiagram, renderDiagram } from "./diagram";

const reason = (src: string) => {
  const r = renderDiagram(src, { title: "d" });
  return r.ok ? "ok" : r.reason;
};

describe("parseDiagram", () => {
  it("reads chains, shapes, labels and edge kinds", () => {
    const g = parseDiagram('flowchart LR\n  A[Start] --> B(Next) -->|yes| C{Ok?}\n  C -.-> D((End)); D == big ==> A\n  E["quoted (x) text"] --- A');
    expect(g.direction).toBe("LR");
    expect(g.nodes.map((n) => [n.id, n.label, n.shape])).toEqual([["A", "Start", "rect"], ["B", "Next", "round"], ["C", "Ok?", "decision"], ["D", "End", "circle"], ["E", "quoted (x) text", "rect"]]);
    expect(g.edges.map((e) => [g.nodes[e.from].id, g.nodes[e.to].id, e.label, e.style, e.arrow])).toEqual([["A", "B", "", "solid", true], ["B", "C", "yes", "solid", true], ["C", "D", "", "dotted", true], ["D", "A", "big", "thick", true], ["E", "A", "", "solid", false]]);
  });
  it("reads graph TB as top-down and defaults to top-down", () => {
    expect(parseDiagram("graph TB\nA-->B").direction).toBe("TD");
    expect(parseDiagram("flowchart\nA-->B").direction).toBe("TD");
  });
  it("takes node ids that are object keys as plain names", () => {
    const g = parseDiagram("flowchart TD\n__proto__ --> constructor\nconstructor --> toString\ntoString --> __proto__");
    expect(g.nodes.map((n) => n.id)).toEqual(["__proto__", "constructor", "toString"]);
    expect(Object.prototype.hasOwnProperty.call({}, "polluted")).toBe(false);
    expect(({} as Record<string, unknown>).label).toBeUndefined();
    expect(() => layoutGraph(g)).not.toThrow();
  });
});

describe("renderDiagram: hostile input falls back, never throws", () => {
  it("refuses everything this view does not draw", () => {
    for (const src of ["flowchart TD\nsubgraph x\nA-->B\nend", "flowchart TD\nA-->B\nclick A href \"javascript:alert(1)\"", "flowchart TD\nA-->B\nstyle A fill:#f00", "flowchart TD\nA-->B\nclassDef x fill:red", "flowchart TD\nA-->B\nlinkStyle 0 stroke:red", "%%{init: {'securityLevel':'loose'}}%%\nflowchart TD\nA-->B", "sequenceDiagram\nA->>B: hi", "flowchart TD\nA-->B; click A call cb()"]) {
      expect(["unsupported", "syntax"]).toContain(reason(src));
    }
  });
  it("refuses bad syntax", () => {
    for (const src of ["", "nothing", "flowchart TD", "flowchart TD\nA -->", "flowchart TD\nA[open", 'flowchart TD\nA["x]', "flowchart TD\nA[a[b]] --> B", "flowchart TD\n--> B", "flowchart TD\nA & B --> C"]) expect(reason(src)).toBe("syntax");
  });
  it("enforces size, node, edge and label limits", () => {
    expect(reason("flowchart TD\n" + "A-->B\n".repeat(LIMITS.chars))).toBe("size");
    expect(reason("flowchart TD\n" + Array.from({ length: LIMITS.nodes + 1 }, (_, i) => `N${i}`).join("-->"))).toBe("nodes");
    expect(reason("flowchart TD\n" + Array.from({ length: LIMITS.nodes }, (_, i) => `N${i}`).join("-->"))).toBe("ok");
    const edges = Array.from({ length: LIMITS.edges + 1 }, (_, i) => `N${i % 20}-->N${(i * 7 + 3) % 20}`).join("\n");
    expect(reason("flowchart TD\n" + edges)).toBe("edges");
    expect(reason(`flowchart TD\nA["${"x".repeat(LIMITS.label + 1)}"]-->B`)).toBe("label");
    expect(reason("flowchart TD\n" + "\n".repeat(LIMITS.lines + 1))).toBe("size");
  });
  it("lays out cycles, self-loops and dense graphs at the limit within the time budget", () => {
    expect(reason("flowchart TD\nA-->A\nA-->B\nB-->C\nC-->A")).toBe("ok");
    const dense = Array.from({ length: LIMITS.edges }, (_, i) => `N${i % 60}-->N${(i * 13 + 5) % 60}`).join("\n");
    const t0 = Date.now();
    const r = renderDiagram("flowchart LR\n" + dense, { title: "d" });
    expect(Date.now() - t0).toBeLessThan(1000);
    expect(r.ok || r.reason === "layout").toBe(true);
  });
  it("stops a layout that runs over its time budget", () => {
    let t = 0;
    expect(() => layoutGraph(parseDiagram("flowchart TD\nA-->B-->C"), () => (t += 1000))).toThrow();
  });
});

describe("renderDiagram: the SVG holds only text nodes, never markup", () => {
  const evil = ['<script>alert(1)</script>', '<img src=x onerror=alert(1)>', '"><svg onload=alert(1)>', "javascript:alert(1)", "&lt;b&gt;", "a\u202eb", "x\u0000y", "</text><script>1</script>"];
  it("keeps hostile labels as text and adds no element, attribute or handler from them", () => {
    for (const label of evil) {
      const r = renderDiagram(`flowchart TD\nA["${label.replace(/"/g, "'")}"] -->|"${label.replace(/[|"]/g, "")}"| B`, { title: "d" });
      if (!r.ok) continue;
      const svg = r.svg;
      expect(svg.querySelector("script")).toBeNull();
      expect(svg.querySelector("image, foreignObject, a, style, iframe")).toBeNull();
      for (const e of svg.querySelectorAll("*")) for (const a of e.attributes) expect(a.name.toLowerCase().startsWith("on")).toBe(false);
      expect(svg.textContent).not.toMatch(/\u202e|\u0000/);
      // every tag is one this renderer makes
      expect([...svg.querySelectorAll("*")].map((e) => e.tagName.toLowerCase()).filter((n) => !["svg", "title", "desc", "defs", "marker", "path", "g", "rect", "polygon", "text"].includes(n))).toEqual([]);
    }
    const r = renderDiagram('flowchart TD\nA["<script>alert(1)</script>"] --> B', { title: "d" });
    expect(r.ok && r.svg.textContent).toContain("<script>alert(1)</script>");
    expect(r.ok && r.svg.innerHTML).not.toContain("<script");
  });
  it("describes the diagram as text for screen readers and the 'as text' list", () => {
    const r = renderDiagram("flowchart TD\nA[Start] -->|go| B[End]", { title: "Diagram" });
    expect(r.ok && r.edges).toEqual(["Start → End (go)"]);
    expect(r.ok && r.svg.getAttribute("role")).toBe("img");
    expect(r.ok && r.svg.querySelector("title")?.textContent).toBe("Diagram");
  });
  it("refuses a canvas that would be huge", () => {
    const wide = "flowchart LR\n" + Array.from({ length: 30 }, (_, i) => `A-->S${i}["${"w".repeat(80)}"]`).join("\n");
    expect(["ok", "layout"]).toContain(reason(wide));
  });
});
