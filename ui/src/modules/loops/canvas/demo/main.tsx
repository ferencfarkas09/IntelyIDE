// A stand-alone page for the canvas with demo data only: used by scripts/shots/loops-canvas.mjs for the screenshots and
// the 200-step drag measurement, and handy for design review (`pnpm --dir ui exec vite`, open this file's path).
//   ?s=empty|build|parallel|invalid|run|big  &theme=light|dark  &lang=en|hu  &select=<step id>
import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { setLocale } from "../../../../i18n";
import "../../../../ui-kit";
import { bigLoop, demoBuildReview, demoEmpty, demoInvalid, demoInvalidReport, demoParallel, demoRunMixed } from "../demo";
import { LoopCanvas } from "../LoopCanvas";
import type { CanvasStore } from "../store";
import type { LoopDef, Report, RunState } from "../../../../bindings/loops";

const q = new URLSearchParams(location.search);
const theme = q.get("theme") === "light" ? "light" : "dark";
document.documentElement.dataset.theme = theme;
document.body.style.background = "var(--surface-1)";

const scenarios: Record<string, { def: LoopDef; report?: Report; run?: RunState; select?: string }> = {
  empty: { def: demoEmpty },
  build: { def: demoBuildReview, select: "review" },
  parallel: { def: demoParallel, select: "impl-api" },
  invalid: { def: demoInvalid, report: demoInvalidReport, select: "stray" },
  run: { def: demoParallel, run: demoRunMixed },
  big: { def: bigLoop(200) },
};
const sc = scenarios[q.get("s") ?? "parallel"] ?? scenarios.parallel;

void setLocale(q.get("lang") === "hu" ? "hu" : "en", { persist: false }).then(() => {
  const [def, setDef] = createSignal(sc.def);
  render(
    () => (
      <LoopCanvas
        def={def()}
        onChange={sc.run ? undefined : setDef}
        report={sc.report}
        run={sc.run}
        templates={sc.def.nodes.length ? undefined : [{ id: "build-and-review", name: "Build and review", description: "Build, test, review and sign off.", nodes: 5 }, { id: "bugfix", name: "Bugfix with repro", description: "Reproduce, fix, verify.", nodes: 7 }]}
        onTemplate={() => setDef(demoBuildReview)}
        storeRef={(s: CanvasStore) => {
          (window as unknown as { __lc: CanvasStore }).__lc = s;
          const id = q.get("select") ?? sc.select;
          if (id && sc.def.nodes.some((n) => n.id === id)) queueMicrotask(() => s.focusNode(id));
        }}
      />
    ),
    document.getElementById("root")!,
  );
});
