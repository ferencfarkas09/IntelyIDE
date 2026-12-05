import { createMemo, createSignal, For, Show } from "solid-js";
import { t } from "../../i18n";
import { ArrowDown, ArrowUp, Bot, Button, Chip, GitMerge, Icon, IconButton, Input, Menu, Plus, Select, SendHorizontal, ShieldCheck, SquareTerminal, TextArea, Trash2, type MenuEntry } from "../../ui-kit";
import { Inspector } from "./Inspector";
import { addStep, idFromTitle, intField, isLinear, MAX_NODES, MODE_CHOICES, moveStep, maxAttempts, NODE_TYPES, nodeLabel, removeStep, returnEdgeOf } from "./logic";
import { ValidationPanel } from "./ValidationPanel";
import type { LoopDef, LoopMode, NodeType, ReportView } from "./types";

const ICONS = { agent: Bot, script: SquareTerminal, humanGate: ShieldCheck, join: GitMerge, deliver: SendHorizontal } as const;

export interface EditorProps {
  def: LoopDef;
  onChange: (next: LoopDef) => void;
  report: ReportView | undefined;
  pending?: boolean;
  /** The step the inspector shows (controlled so the validation panel and the list stay in step). */
  selected: string | undefined;
  onSelect: (id: string | undefined) => void;
}

/** The ordered step list: add, reorder and remove steps, the settings of the loop, the inspector of the chosen step and the live validation. */
export function Editor(props: EditorProps) {
  const linear = createMemo(() => isLinear(props.def));
  const issueCount = (id: string) => (props.report?.errors ?? []).filter((i) => i.nodeIds.includes(id)).length;
  const warnCount = (id: string) => (props.report?.warnings ?? []).filter((i) => i.nodeIds.includes(id)).length;
  const [adding, setAdding] = createSignal(false);
  const add = (ty: NodeType) => {
    const at = props.selected ? props.def.nodes.findIndex((n) => n.id === props.selected) + 1 : undefined;
    const next = addStep(props.def, ty, at);
    props.onChange(next);
    props.onSelect(next.nodes.find((n) => !props.def.nodes.some((o) => o.id === n.id))?.id);
  };
  // a join closes parallel branches, which the list cannot draw: it is not offered here (the canvas will)
  const entries = (): MenuEntry[] => NODE_TYPES.filter((ty) => ty !== "join").map((ty) => ({ label: t(`loops.kind.${ty}` as never), icon: ICONS[ty], onSelect: () => add(ty) }));
  const move = (i: number, by: number) => props.onChange(moveStep(props.def, i, i + by));
  const meta = (patch: Partial<LoopDef>) => props.onChange({ ...props.def, ...patch });

  return (
    <div class="loops-editor" data-testid="loops-editor">
      <div class="loops-editor__main">
        <section class="loops-settings" aria-label={t("loops.settings.title")}>
          <label class="loops-field"><span>{t("loops.settings.name")}</span>
            <Input aria-label={t("loops.settings.name")} value={props.def.name} onInput={(e) => meta({ name: e.currentTarget.value })} />
          </label>
          <label class="loops-field"><span>{t("loops.settings.id")}</span>
            <Input size="sm" class="loops-mono" aria-label={t("loops.settings.id")} value={props.def.id} onChange={(e) => meta({ id: idFromTitle(e.currentTarget.value, []) })} />
          </label>
          <label class="loops-field loops-field--wide"><span>{t("loops.settings.description")}</span>
            <TextArea aria-label={t("loops.settings.description")} rows={2} value={props.def.description} onInput={(e) => meta({ description: e.currentTarget.value })} />
          </label>
          <label class="loops-field"><span>{t("loops.settings.approval")}</span>
            <Select<string> size="sm" aria-label={t("loops.settings.approval")} value={props.def.approval} options={[...(props.def.approval === "readOnly" ? [{ value: "readOnly", label: t("loops.mode.readOnly") }] : []), ...MODE_CHOICES.map((m) => ({ value: m.mode as string, label: t(m.label) }))]} onChange={(v) => meta({ approval: v as LoopMode })} />
            <span class="loops-hint">{t("loops.mode.narrowOnly")}</span>
          </label>
          <div class="loops-row2">
            <label class="loops-field"><span>{t("loops.settings.maxTokens")}</span>
              <Input size="sm" inputMode="numeric" aria-label={t("loops.settings.maxTokens")} value={String(props.def.budget.maxTokens ?? "")} onChange={(e) => meta({ budget: { ...props.def.budget, maxTokens: intField(e.currentTarget.value, 1000, 100_000_000, props.def.budget.maxTokens ?? 600000) } })} />
            </label>
            <label class="loops-field"><span>{t("loops.settings.maxMinutes")}</span>
              <Input size="sm" inputMode="numeric" aria-label={t("loops.settings.maxMinutes")} value={String(Math.round((props.def.budget.maxSeconds ?? 0) / 60))} onChange={(e) => meta({ budget: { ...props.def.budget, maxSeconds: intField(e.currentTarget.value, 1, 24 * 60, Math.round((props.def.budget.maxSeconds ?? 5400) / 60)) * 60 } })} />
            </label>
          </div>
          <Inputs def={props.def} onChange={props.onChange} />
        </section>

        <section class="loops-steps" aria-label={t("loops.steps.title")}>
          <h3 class="loops-h">
            {t("loops.steps.title")}
            <span class="loops-spacer" />
            <Menu open={adding()} onOpenChange={setAdding} items={entries()} aria-label={t("loops.steps.addMenu")} trigger={(p) => <Button size="sm" variant="secondary" icon={Plus} disabled={props.def.nodes.length >= MAX_NODES} {...p}>{t("loops.steps.add")}</Button>} />
          </h3>
          <Show when={!linear()}>
            <p class="loops-note" role="note" data-testid="loops-notlinear">{t("loops.steps.notLinear")}</p>
          </Show>
          <Show when={props.def.nodes.length === 0}>
            <p class="loops-empty">{t("loops.steps.empty")}</p>
          </Show>
          <ol class="loops-list">
            <For each={props.def.nodes}>
              {(n, i) => (
                <li class="loops-step" data-selected={props.selected === n.id ? "" : undefined} data-invalid={issueCount(n.id) ? "" : undefined}>
                  <span class="loops-step__num" aria-hidden="true">{i() + 1}</span>
                  <button type="button" class="loops-step__body" aria-current={props.selected === n.id ? "true" : undefined} onClick={() => props.onSelect(n.id)}>
                    <Icon icon={ICONS[n.spec.type]} size={16} />
                    <span class="loops-step__title">{nodeLabel(n)}</span>
                    <span class="loops-step__kind">{t(`loops.kind.${n.spec.type}` as never)}</span>
                    <Show when={returnEdgeOf(props.def, n.id)}>{(r) => <span class="loops-step__ret" title={t("loops.return.chip", { to: r().to, n: r().maxAttempts ?? 1 })}>{t("loops.return.chipShort", { to: r().to, n: r().maxAttempts ?? 1 })}</span>}</Show>
                    <Show when={maxAttempts(props.def, n.id) > 1}>
                      <span class="loops-step__att">{t("loops.steps.upTo", { n: maxAttempts(props.def, n.id) })}</span>
                    </Show>
                    <Show when={issueCount(n.id)}>
                      <span class="loops-step__flag" data-tone="danger" role="img" aria-label={t("loops.steps.errors", { n: issueCount(n.id) })}>{issueCount(n.id)}</span>
                    </Show>
                    <Show when={!issueCount(n.id) && warnCount(n.id)}>
                      <span class="loops-step__flag" data-tone="warn" role="img" aria-label={t("loops.steps.warnings", { n: warnCount(n.id) })}>{warnCount(n.id)}</span>
                    </Show>
                  </button>
                  <Show when={linear()}>
                    <span class="loops-step__tools">
                      <IconButton icon={ArrowUp} size="sm" label={t("loops.steps.up", { name: nodeLabel(n) })} disabled={i() === 0} onClick={() => move(i(), -1)} />
                      <IconButton icon={ArrowDown} size="sm" label={t("loops.steps.down", { name: nodeLabel(n) })} disabled={i() === props.def.nodes.length - 1} onClick={() => move(i(), 1)} />
                      <IconButton icon={Trash2} size="sm" label={t("loops.steps.remove", { name: nodeLabel(n) })} onClick={() => (props.onChange(removeStep(props.def, n.id)), props.selected === n.id && props.onSelect(undefined))} />
                    </span>
                  </Show>
                </li>
              )}
            </For>
          </ol>
        </section>
      </div>
      <aside class="loops-editor__side">
        <Inspector def={props.def} nodeId={props.selected} onChange={props.onChange} readOnlyStructure={!linear()} invalid={!!props.selected && issueCount(props.selected) > 0} />
        <ValidationPanel report={props.report} pending={props.pending} selected={props.selected} onSelect={(x) => x.nodeId && props.onSelect(x.nodeId)} />
      </aside>
    </div>
  );
}

function Inputs(props: { def: LoopDef; onChange: (d: LoopDef) => void }) {
  const set = (i: number, patch: Partial<LoopDef["inputs"][number]>) => props.onChange({ ...props.def, inputs: props.def.inputs.map((x, k) => (k === i ? { ...x, ...patch } : x)) });
  return (
    <div class="loops-inputs" role="group" aria-label={t("loops.inputs.title")}>
      <span class="loops-h2">{t("loops.inputs.title")}</span>
      <For each={props.def.inputs}>
        {(x, i) => (
          <div class="loops-input-row">
            <Input size="sm" class="loops-mono" aria-label={t("loops.inputs.id")} value={x.id} onChange={(e) => set(i(), { id: idFromTitle(e.currentTarget.value, props.def.inputs.filter((_, k) => k !== i()).map((y) => y.id)) })} />
            <Input size="sm" aria-label={t("loops.inputs.label")} value={x.label} onInput={(e) => set(i(), { label: e.currentTarget.value })} />
            <IconButton icon={Trash2} size="sm" label={t("loops.inputs.remove", { id: x.id })} onClick={() => props.onChange({ ...props.def, inputs: props.def.inputs.filter((_, k) => k !== i()) })} />
          </div>
        )}
      </For>
      <Button size="sm" variant="ghost" icon={Plus} onClick={() => props.onChange({ ...props.def, inputs: [...props.def.inputs, { id: idFromTitle("input", props.def.inputs.map((y) => y.id)), label: "", required: true, maxChars: 4000 }] })}>{t("loops.inputs.add")}</Button>
    </div>
  );
}
