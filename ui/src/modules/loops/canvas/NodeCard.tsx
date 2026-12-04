// One step of the canvas, drawn as an SVG group: kind label, title, chips (role, provider and model, place, approval),
// ports, a validation badge and, in run mode, status, attempt, resource use and deliverable versions. The group is the
// accessible object: a focusable option with a full spoken label.
import { For, Show, createMemo, type JSX } from "solid-js";
import type { Node, NodeSpec } from "../../../bindings/loops";
import { t, type MessageKey } from "../../../i18n";
import { NODE_H, NODE_W } from "./geometry";
import { worst } from "./issues";
import { nodeTitle } from "./model";
import { compactNumber, duration } from "./overlay";
import type { CanvasStore } from "./store";

const CHAR = 5.9; // average glyph width of the 10.5px chip font, in px (a heuristic: SVG cannot measure before it is drawn)
const clip = (s: string, px: number, charW = CHAR): string => {
  const max = Math.max(1, Math.floor(px / charW));
  return s.length <= max ? s : `${s.slice(0, Math.max(1, max - 1))}…`;
};

interface ChipSpec {
  text: string;
  tone?: "plain" | "accent" | "ok" | "warn" | "danger" | "info";
  dot?: string;
}

function ChipRow(props: { chips: ChipSpec[]; x: number; y: number; width: number }): JSX.Element {
  const laid = createMemo(() => {
    let x = props.x;
    const out: { c: ChipSpec; x: number; w: number; text: string }[] = [];
    for (const c of props.chips) {
      const room = props.x + props.width - x;
      if (room < 28) break;
      const lead = c.dot ? 10 : 0;
      const text = clip(c.text, Math.min(room - 14 - lead, 150));
      const w = Math.min(room, text.length * CHAR + 14 + lead);
      out.push({ c, x, w, text });
      x += w + 5;
    }
    return out;
  });
  return (
    <g transform={`translate(0 ${props.y})`}>
      <For each={laid()}>
        {(l) => (
          <g class="lc-chip" data-tone={l.c.tone ?? "plain"}>
            <rect x={l.x} y={0} width={l.w} height={17} rx={8.5} />
            <Show when={l.c.dot}>
              <circle cx={l.x + 9} cy={8.5} r={2.6} class="lc-chip-dot" style={{ fill: l.c.dot }} />
            </Show>
            <text x={l.x + (l.c.dot ? 17 : 7)} y={12}>{l.text}</text>
          </g>
        )}
      </For>
    </g>
  );
}

const PROVIDER_DOT: Record<string, string> = { claude: "var(--accent-text)", codex: "var(--info)", gemini: "var(--ok)" };
const shortModel = (m: string) => m.replace(/^claude-/, "");

function chipsFor(spec: NodeSpec, node: Node, runMode: boolean, resolveTitle: (id: string) => string): { row1: ChipSpec[]; row2: ChipSpec[]; line?: string } {
  switch (spec.type) {
    case "agent": {
      const place = spec.place?.kind === "server" ? t("loops.canvas.place.server", { id: spec.place.id }) : spec.place?.kind === "sandbox" ? t("loops.canvas.place.sandbox") : t("loops.canvas.place.local");
      return {
        row1: [{ text: spec.role, tone: "accent" }, { text: shortModel(spec.model), dot: PROVIDER_DOT[spec.provider] ?? "var(--text-3)" }],
        row2: runMode ? [] : [{ text: place }, ...(spec.approval ? [{ text: t(`loops.canvas.approval.${spec.approval}` as MessageKey), tone: spec.approval === "automatic" ? ("warn" as const) : ("plain" as const) }] : [])],
      };
    }
    case "script":
      return { row1: [{ text: spec.argv.length ? spec.argv.join(" ") : "—", tone: "plain" }], row2: runMode ? [] : [{ text: t("loops.canvas.chip.timeout", { secs: spec.timeoutSecs }) }] };
    case "humanGate":
      return { row1: [{ text: t("loops.canvas.chip.gate"), tone: "warn" }], row2: [], line: runMode ? undefined : spec.message };
    case "join":
      return { row1: [{ text: t(spec.mode === "all" ? "loops.canvas.chip.joinAll" : "loops.canvas.chip.joinAny") }], row2: [] };
    case "deliver":
      return { row1: [{ text: t("loops.canvas.chip.deliverFrom", { step: resolveTitle(spec.from) || "—" }), tone: "ok" }], row2: [] };
  }
  void node;
}

export function NodeCard(props: { id: string; store: CanvasStore; onElement?: (id: string, el: SVGGElement | undefined) => void }): JSX.Element {
  const s = props.store;
  const node = () => s.index().nodes.get(props.id);
  const pos = () => s.posOf(props.id) ?? { x: 0, y: 0 };
  const flags = () => s.issues().byNode.get(props.id);
  const sev = () => worst(flags());
  const run = () => s.overlay()?.nodes.get(props.id);
  const selected = () => s.selNodes().has(props.id);
  const linkTarget = () => {
    const l = s.link();
    return l ? l.targets[l.index] === props.id : false;
  };
  const linkSource = () => s.link()?.from === props.id;
  const connectTarget = () => s.connecting()?.target === props.id;
  const tabbable = () => (s.focusId() ? s.focusId() === props.id : s.order()[0] === props.id);
  const kindLabel = () => {
    const n = node();
    return n ? t(`loops.canvas.kind.${n.spec.type}` as MessageKey).toLocaleUpperCase() : "";
  };
  const chips = createMemo(() => {
    const n = node();
    return n ? chipsFor(n.spec, n, !!s.overlay(), s.titleOf) : { row1: [], row2: [] };
  });
  const row2 = createMemo<ChipSpec[]>(() => {
    const r = run();
    if (!r) return chips().row2;
    const out: ChipSpec[] = [];
    if (r.tokens != null) out.push({ text: `${compactNumber(r.tokens)} tok` });
    if (r.durationMs != null) out.push({ text: duration(r.durationMs) });
    for (const v of r.versions.slice(-3)) out.push({ text: t("loops.canvas.run.version", { n: v }), tone: "accent" });
    return out;
  });
  const statusText = () => {
    const r = run();
    return r ? `${t(`loops.canvas.run.${r.display}` as MessageKey)}${r.attempt > 0 ? ` · ${r.attempt}/${r.maxAttempts}` : ""}` : "";
  };
  const titleText = () => {
    const n = node();
    return n ? nodeTitle(n) : props.id;
  };
  const tip = () => {
    const f = (flags() ?? []).map((x) => `${x.severity === "error" ? "✕" : "▲"} ${x.issue.code}`);
    return [titleText(), ...f].join("\n");
  };
  const badgeX = NODE_W - 22;

  return (
    <Show when={node()}>
      <g
        ref={(el) => props.onElement?.(props.id, el)}
        class="lc-node"
        data-id={props.id}
        data-kind={node()!.spec.type}
        data-status={run()?.display}
        data-sev={sev() ?? undefined}
        classList={{ "is-selected": selected(), "is-link-target": linkTarget(), "is-link-source": linkSource(), "is-connect-target": connectTarget(), "is-dragging": !!s.offsetOf(props.id)() }}
        transform={`translate(${pos().x} ${pos().y})`}
        role="option"
        tabindex={tabbable() ? 0 : -1}
        aria-selected={selected()}
        aria-label={s.nodeLabel(props.id)}
        onFocus={() => s.focusId() !== props.id && s.setFocusId(props.id)}
      >
        <title>{tip()}</title>
        <rect class="lc-card" width={NODE_W} height={NODE_H} rx={10} />
        <rect class="lc-focus" x={-4} y={-4} width={NODE_W + 8} height={NODE_H + 8} rx={13} />
        <text class="lc-kind" x={14} y={21}>{kindLabel()}</text>
        <text class="lc-title" x={14} y={45}>{clip(titleText(), NODE_W - (sev() ? 52 : 28), 7.3)}</text>
        <ChipRow chips={chips().row1} x={14} y={56} width={NODE_W - 28} />
        <Show when={chips().line}>
          <text class="lc-line" x={14} y={85}>{clip(chips().line!, NODE_W - 28)}</text>
        </Show>
        <ChipRow chips={row2()} x={14} y={77} width={NODE_W - 28} />

        <Show when={run()}>
          {(r) => (
            <g class="lc-status" data-display={r().display}>
              <rect x={NODE_W - 12 - (statusText().length * CHAR + 22)} y={9} width={statusText().length * CHAR + 22} height={18} rx={9} />
              <circle cx={NODE_W - 12 - (statusText().length * CHAR + 22) + 10} cy={18} r={3.2} class="lc-status-dot" />
              <text x={NODE_W - 12 - (statusText().length * CHAR + 22) + 18} y={21.5}>{statusText()}</text>
            </g>
          )}
        </Show>
        <Show when={run() && run()!.display === "running"}>
          <rect class="lc-progress" x={10} y={NODE_H - 5} width={NODE_W - 20} height={3} rx={1.5} />
        </Show>

        <Show when={sev()}>
          <g class="lc-badge" data-sev={sev()!} transform={`translate(${run() ? 14 + clip(titleText(), NODE_W - 52, 7.3).length * 7.3 + 6 : badgeX} ${run() ? 33 : 8})`} role="img" aria-label={t(sev() === "error" ? "loops.canvas.badge.error" : "loops.canvas.badge.warning")}>
            <Show when={sev() === "error"} fallback={<path d="M7 0.5 13.5 12.5H0.5Z" stroke-linejoin="round" />}>
              <circle cx={7} cy={7} r={7} />
            </Show>
            <text x={7} y={sev() === "error" ? 10.5 : 11.2}>{(flags()?.length ?? 0) > 1 ? String(flags()!.length) : "!"}</text>
          </g>
        </Show>

        <circle class="lc-port lc-port-in" cx={0} cy={NODE_H / 2} r={5} />
        <circle class="lc-port lc-port-out" cx={NODE_W} cy={NODE_H / 2} r={5} />
      </g>
    </Show>
  );
}
