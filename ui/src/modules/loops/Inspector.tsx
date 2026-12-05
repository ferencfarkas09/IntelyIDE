import { createMemo, For, Show } from "solid-js";
import { t } from "../../i18n";
import { Chip, Input, Select, Switch, TextArea } from "../../ui-kit";
import { csv, intField, joinLines, MODE_CHOICES, nodeLabel, offeredMode, parseCsv, patchNode, patchSpec, PROVIDERS, returnEdgeOf, returnTargets, setReturn, splitLines, variableChoices, canReturn } from "./logic";
import type { AgentSpec, ApprovalMode, DeliverSpec, GateSpec, JoinSpec, LoopDef, Place, ScriptSpec } from "./types";

export interface InspectorProps {
  def: LoopDef;
  nodeId: string | undefined;
  onChange: (next: LoopDef) => void;
  /** The ids the validation points at, to mark the fields' step. */
  invalid?: boolean;
  readOnlyStructure?: boolean;
}

const modeOptions = (current: ApprovalMode | null | undefined, inherit: boolean) => {
  const base = MODE_CHOICES.map((m) => ({ value: m.mode as string, label: t(m.label) }));
  // a loop file may carry the read-only mode: shown, so it is not silently changed
  if (current === "readOnly") base.unshift({ value: "readOnly", label: t("loops.mode.readOnly") });
  return inherit ? [{ value: "", label: t("loops.mode.inherit") }, ...base] : base;
};

/** The settings of one step. The visual canvas of the next version reuses this component unchanged: it only needs a loop, a step id and a change callback. */
export function Inspector(props: InspectorProps) {
  const node = createMemo(() => props.def.nodes.find((n) => n.id === props.nodeId));
  const patch = <T,>(p: Partial<T>) => props.onChange(patchSpec(props.def, props.nodeId!, p as never));
  const retTargets = createMemo(() => (node() ? returnTargets(props.def, node()!.id) : []));
  const ret = createMemo(() => (node() ? returnEdgeOf(props.def, node()!.id) : undefined));

  const AgentFields = (p: { s: AgentSpec }) => {
    const provider = () => PROVIDERS.find((x) => x.id === p.s.provider);
    return (
      <>
        <label class="loops-field"><span>{t("loops.field.prompt")}</span>
          <TextArea aria-label={t("loops.field.prompt")} rows={6} value={p.s.prompt} onInput={(e) => patch<AgentSpec>({ prompt: e.currentTarget.value })} />
          <Show when={variableChoices(props.def, node()!.id).length}>
            <span class="loops-vars" role="group" aria-label={t("loops.field.insertVar")}>
              <For each={variableChoices(props.def, node()!.id)}>{(v) => <Chip size="sm" title={t("loops.field.insertVar")} onClick={() => patch<AgentSpec>({ prompt: `${p.s.prompt}${p.s.prompt && !p.s.prompt.endsWith("\n") ? " " : ""}${v}` })}>{v}</Chip>}</For>
            </span>
          </Show>
        </label>
        <label class="loops-field"><span>{t("loops.field.role")}</span>
          <Input size="sm" aria-label={t("loops.field.role")} value={p.s.role} onInput={(e) => patch<AgentSpec>({ role: e.currentTarget.value })} />
        </label>
        <div class="loops-field" role="group" aria-label={t("loops.field.provider")}>
          <span>{t("loops.field.provider")}</span>
          <span class="loops-chips">
            <For each={PROVIDERS}>{(pr) => <Chip size="sm" pressed={p.s.provider === pr.id} onClick={() => patch<AgentSpec>({ provider: pr.id, model: pr.models[0] ?? p.s.model })}>{pr.id}</Chip>}</For>
          </span>
        </div>
        <div class="loops-field" role="group" aria-label={t("loops.field.model")}>
          <span>{t("loops.field.model")}</span>
          <Input size="sm" class="loops-mono" aria-label={t("loops.field.model")} value={p.s.model} onInput={(e) => patch<AgentSpec>({ model: e.currentTarget.value })} />
          <Show when={provider()?.models.length}>
            <span class="loops-chips">
              <For each={provider()!.models}>{(m) => <Chip size="sm" pressed={p.s.model === m} onClick={() => patch<AgentSpec>({ model: m })}>{m}</Chip>}</For>
            </span>
          </Show>
        </div>
        <div class="loops-field"><span>{t("loops.field.place")}</span>
          <Select<string> size="sm" aria-label={t("loops.field.place")} value={p.s.place.kind} options={[{ value: "local", label: t("loops.place.local") }, { value: "server", label: t("loops.place.server") }, { value: "sandbox", label: t("loops.place.sandbox") }]}
            onChange={(k) => patch<AgentSpec>({ place: (k === "server" ? { kind: "server", id: "" } : { kind: k }) as Place })} />
          <Show when={p.s.place.kind !== "local"}><p class="loops-note" role="note">{t("loops.place.notYet")}</p></Show>
          <Show when={p.s.place.kind === "server"}>
            <Input size="sm" aria-label={t("loops.place.serverId")} placeholder={t("loops.place.serverId")} value={(p.s.place as { id: string }).id} onInput={(e) => patch<AgentSpec>({ place: { kind: "server", id: e.currentTarget.value } })} />
          </Show>
        </div>
        <ModeField current={p.s.approval ?? null} inherit onPick={(m) => patch<AgentSpec>({ approval: m })} />
        <div class="loops-row2">
          <label class="loops-field"><span>{t("loops.field.timeout")}</span>
            <Input size="sm" inputMode="numeric" aria-label={t("loops.field.timeout")} value={String(p.s.timeoutSecs)} onChange={(e) => patch<AgentSpec>({ timeoutSecs: intField(e.currentTarget.value, 1, 86_400, p.s.timeoutSecs) })} />
          </label>
          <label class="loops-field"><span>{t("loops.field.tokenBudget")}</span>
            <Input size="sm" inputMode="numeric" aria-label={t("loops.field.tokenBudget")} value={String(p.s.tokenBudget)} onChange={(e) => patch<AgentSpec>({ tokenBudget: intField(e.currentTarget.value, 1, 10_000_000, p.s.tokenBudget) })} />
          </label>
        </div>
        <label class="loops-field"><span>{t("loops.field.writes")}</span>
          <Input size="sm" class="loops-mono" aria-label={t("loops.field.writes")} placeholder="src, tests" value={csv(p.s.writes)} onChange={(e) => patch<AgentSpec>({ writes: parseCsv(e.currentTarget.value) })} />
        </label>
      </>
    );
  };

  const ModeField = (p: { current: ApprovalMode | null; inherit: boolean; onPick: (m: ApprovalMode | null) => void }) => (
    <label class="loops-field"><span>{t("loops.field.approval")}</span>
      <Select<string> size="sm" aria-label={t("loops.field.approval")} value={p.current ?? ""} options={modeOptions(p.current, p.inherit)} onChange={(v) => p.onPick(v === "" ? null : (v as ApprovalMode))} />
      <p class="loops-note" role="note">{t("loops.mode.narrowOnly")}</p>
    </label>
  );

  const ScriptFields = (p: { s: ScriptSpec }) => (
    <>
      <label class="loops-field"><span>{t("loops.field.argv")}</span>
        <TextArea aria-label={t("loops.field.argv")} class="loops-mono" rows={4} value={joinLines(p.s.argv)} onInput={(e) => patch<ScriptSpec>({ argv: splitLines(e.currentTarget.value) })} />
        <span class="loops-hint">{t("loops.field.argvHint")}</span>
      </label>
      <label class="loops-field"><span>{t("loops.field.stdin")}</span>
        <TextArea aria-label={t("loops.field.stdin")} class="loops-mono" rows={2} value={p.s.stdin ?? ""} onInput={(e) => patch<ScriptSpec>({ stdin: e.currentTarget.value === "" ? null : e.currentTarget.value })} />
      </label>
      <label class="loops-field"><span>{t("loops.field.env")}</span>
        <TextArea aria-label={t("loops.field.env")} class="loops-mono" rows={2} placeholder="LOOP_VAR_TICKET={{inputs.ticket}}" value={p.s.env.map((b) => `${b.name}=${b.value}`).join("\n")}
          onInput={(e) => patch<ScriptSpec>({ env: splitLines(e.currentTarget.value).filter((l) => l.includes("=")).map((l) => ({ name: l.slice(0, l.indexOf("=")).trim(), value: l.slice(l.indexOf("=") + 1) })) })} />
        <span class="loops-hint">{t("loops.field.envHint", { a: "{{inputs.x}}", b: "{{steps.y.summary}}" })}</span>
      </label>
      <label class="loops-field"><span>{t("loops.field.timeout")}</span>
        <Input size="sm" inputMode="numeric" aria-label={t("loops.field.timeout")} value={String(p.s.timeoutSecs)} onChange={(e) => patch<ScriptSpec>({ timeoutSecs: intField(e.currentTarget.value, 1, 86_400, p.s.timeoutSecs) })} />
      </label>
      <label class="loops-field"><span>{t("loops.field.writes")}</span>
        <Input size="sm" class="loops-mono" aria-label={t("loops.field.writes")} value={csv(p.s.writes)} onChange={(e) => patch<ScriptSpec>({ writes: parseCsv(e.currentTarget.value) })} />
      </label>
      <p class="loops-note" role="note">{t("loops.script.trustNote")}</p>
    </>
  );

  return (
    <section class="loops-inspector" aria-label={t("loops.inspector.title")} data-testid="loops-inspector">
      <Show when={node()} fallback={<p class="loops-empty">{t("loops.inspector.none")}</p>}>
        {(n) => (
          <>
            <h3 class="loops-h">{t("loops.inspector.title")}<span class="loops-kind">{t(`loops.kind.${n().spec.type}` as never)}</span></h3>
            <label class="loops-field"><span>{t("loops.field.title")}</span>
              <Input size="sm" aria-label={t("loops.field.title")} value={n().title} placeholder={n().id} onInput={(e) => props.onChange(patchNode(props.def, n().id, (x) => ({ ...x, title: e.currentTarget.value })))} />
            </label>
            <p class="loops-id">{t("loops.field.id")}: <code>{n().id}</code></p>
            {n().spec.type === "agent" ? <AgentFields s={n().spec as AgentSpec} /> : null}
            {n().spec.type === "script" ? <ScriptFields s={n().spec as ScriptSpec} /> : null}
            <Show when={n().spec.type === "humanGate"}>
              <label class="loops-field"><span>{t("loops.field.gateMessage")}</span>
                <TextArea aria-label={t("loops.field.gateMessage")} rows={3} value={(n().spec as GateSpec).message} onInput={(e) => patch<GateSpec>({ message: e.currentTarget.value })} />
              </label>
            </Show>
            <Show when={n().spec.type === "join"}>
              <label class="loops-field"><span>{t("loops.field.joinMode")}</span>
                <Select<string> size="sm" aria-label={t("loops.field.joinMode")} value={(n().spec as JoinSpec).mode} options={[{ value: "all", label: t("loops.join.all") }, { value: "any", label: t("loops.join.any") }]} onChange={(m) => patch<JoinSpec>({ mode: m as "all" | "any" })} />
              </label>
            </Show>
            <Show when={n().spec.type === "deliver"}>
              <label class="loops-field"><span>{t("loops.field.deliverTitle")}</span>
                <Input size="sm" aria-label={t("loops.field.deliverTitle")} value={(n().spec as DeliverSpec).title} onInput={(e) => patch<DeliverSpec>({ title: e.currentTarget.value })} />
              </label>
              <label class="loops-field"><span>{t("loops.field.deliverFrom")}</span>
                <Select<string> size="sm" aria-label={t("loops.field.deliverFrom")} value={(n().spec as DeliverSpec).from} placeholder={t("loops.field.chooseStep")}
                  options={props.def.nodes.filter((x) => x.spec.type === "agent" || x.spec.type === "script").map((x) => ({ value: x.id, label: nodeLabel(x) }))} onChange={(v) => patch<DeliverSpec>({ from: v })} />
              </label>
            </Show>
            <Show when={canReturn(n()) && !props.readOnlyStructure}>
              <fieldset class="loops-return">
                <legend>{t(n().spec.type === "humanGate" ? "loops.return.titleGate" : "loops.return.title")}</legend>
                <label class="loops-switch"><Switch checked={!!ret()} aria-label={t("loops.return.enable")} onChange={(on) => props.onChange(setReturn(props.def, n().id, on ? (retTargets()[0]?.id ?? n().id) : undefined, 2))} /><span>{t("loops.return.enable")}</span></label>
                <Show when={ret()}>
                  {(r) => (
                    <div class="loops-row2">
                      <label class="loops-field"><span>{t("loops.return.target")}</span>
                        <Select<string> size="sm" aria-label={t("loops.return.target")} value={r().to} options={retTargets().map((x) => ({ value: x.id, label: nodeLabel(x) }))} onChange={(to) => props.onChange(setReturn(props.def, n().id, to, r().maxAttempts ?? 2))} />
                      </label>
                      <label class="loops-field"><span>{t("loops.return.attempts")}</span>
                        <Select<string> size="sm" aria-label={t("loops.return.attempts")} value={String(r().maxAttempts ?? 2)} options={[1, 2, 3, 4, 5].map((k) => ({ value: String(k), label: String(k) }))} onChange={(k) => props.onChange(setReturn(props.def, n().id, r().to, Number(k)))} />
                      </label>
                    </div>
                  )}
                </Show>
                <p class="loops-note" role="note">{t("loops.return.note")}</p>
              </fieldset>
            </Show>
          </>
        )}
      </Show>
      <Show when={props.invalid}><span class="loops-visually-hidden" role="status">{t("loops.inspector.hasIssues")}</span></Show>
    </section>
  );
}

export { offeredMode };
