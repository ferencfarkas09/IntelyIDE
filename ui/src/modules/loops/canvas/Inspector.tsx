// A thin inspector for the selected step or connection. It exists so the canvas works on its own; once the step-list
// editor of Loops 1b is in, the host passes its own panel through the `inspector` prop of LoopCanvas and this one is not
// used. It edits only what the ops module can write (fields of a step's spec, a title, an edge kind and attempts).
import { For, Show, createMemo, type JSX } from "solid-js";
import type { AgentSpec, ApprovalMode, EdgeKind, NodeSpec } from "../../../bindings/loops";
import { t, type MessageKey } from "../../../i18n";
import { Input, Select, TextArea } from "../../../ui-kit";
import { issueText, type Flag } from "./issues";
import { MAX_RETURN_ATTEMPTS, nodeTitle } from "./model";
import { kindsForEdge } from "./rules";
import type { CanvasStore } from "./store";

const APPROVALS: ApprovalMode[] = ["readOnly", "ask", "edit", "automatic"];

function Field(props: { label: string; children: JSX.Element }): JSX.Element {
  return (
    <label class="lc-field">
      <span class="lc-field-label">{props.label}</span>
      {props.children}
    </label>
  );
}

function Problems(props: { flags: readonly Flag[]; store: CanvasStore }): JSX.Element {
  return (
    <section class="lc-problems" aria-label={t("loops.canvas.inspector.problems")}>
      <h4 class="lc-h">{t("loops.canvas.inspector.problems")}</h4>
      <Show when={props.flags.length} fallback={<p class="lc-hint">{t("loops.canvas.inspector.noProblems")}</p>}>
        <ul>
          <For each={props.flags}>
            {(f) => (
              <li data-sev={f.severity}>
                <span class="lc-sev" aria-label={t(f.severity === "error" ? "loops.canvas.badge.error" : "loops.canvas.badge.warning")}>{f.severity === "error" ? "✕" : "▲"}</span> {issueText(f.issue, props.store.titleOf)}
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

export function Inspector(props: { store: CanvasStore; onOpenStepList?: () => void }): JSX.Element {
  const s = props.store;
  const nodeId = () => (s.selection().nodes.length === 1 && !s.selection().edges.length ? s.selection().nodes[0] : null);
  const edgeId = () => (s.selection().edges.length === 1 && !s.selection().nodes.length ? s.selection().edges[0] : null);
  const node = () => (nodeId() ? s.index().nodes.get(nodeId()!) : undefined);
  const edge = () => (edgeId() ? s.index().edges.get(edgeId()!) : undefined);
  const ro = () => s.readOnly();
  const patchSpec = (id: string, spec: Record<string, unknown>) => s.editNode(id, { spec: spec as Partial<AgentSpec> });
  const spec = createMemo<NodeSpec | undefined>(() => node()?.spec);
  const agent = () => (spec()?.type === "agent" ? (spec() as Extract<NodeSpec, { type: "agent" }>) : undefined);
  const kindOptions = createMemo(() => (edge() ? kindsForEdge(s.def(), edge()!).concat(edge()!.kind).filter((k, i, a) => a.indexOf(k) === i) : []));
  const num = (v: string, min = 1) => Math.max(min, Math.round(Number(v) || min));

  return (
    <aside class="lc-inspector" aria-label={t("loops.canvas.inspector.title")}>
      <h3 class="lc-h">{t("loops.canvas.inspector.title")}</h3>
      <Show when={ro()}>
        <p class="lc-hint">{t("loops.canvas.run.readOnly")}</p>
      </Show>
      <Show when={node()} fallback={
        <Show when={edge()} fallback={<p class="lc-hint">{s.selection().nodes.length > 1 ? t("loops.canvas.inspector.many", { n: s.selection().nodes.length }) : t("loops.canvas.inspector.none")}</p>}>
          {(e) => (
            <div class="lc-fields">
              <p class="lc-sub">{t("loops.canvas.a11y.edge", { kind: t(`loops.canvas.edge.${e().kind}` as MessageKey), from: s.titleOf(e().from), to: s.titleOf(e().to) })}</p>
              <Field label={t("loops.canvas.field.edgeKind")}>
                <Select aria-label={t("loops.canvas.field.edgeKind")} size="sm" disabled={ro()} value={e().kind} options={kindOptions().map((k) => ({ value: k, label: t(`loops.canvas.edge.${k}` as MessageKey) }))} onChange={(k) => s.editEdgeKind(e().id, k as EdgeKind)} />
              </Field>
              <Show when={e().kind === "return"}>
                <Field label={t("loops.canvas.field.maxAttempts")}>
                  <Input type="number" size="sm" min={1} max={MAX_RETURN_ATTEMPTS} disabled={ro()} value={e().maxAttempts ?? ""} onInput={(ev) => s.editAttempts(e().id, num(ev.currentTarget.value))} />
                </Field>
              </Show>
              <Problems flags={s.issues().byEdge.get(e().id) ?? []} store={s} />
            </div>
          )}
        </Show>
      }>
        {(n) => (
          <div class="lc-fields">
            <p class="lc-sub">{t(`loops.canvas.kind.${n().spec.type}` as MessageKey)} · {t("loops.canvas.inspector.stepId", { id: n().id })}</p>
            <Field label={t("loops.canvas.field.title")}>
              <Input size="sm" disabled={ro()} value={n().title ?? ""} placeholder={nodeTitle({ ...n(), title: undefined })} onInput={(ev) => s.editNode(n().id, { title: ev.currentTarget.value })} />
            </Field>
            <Show when={agent()}>
              {(a) => (
                <>
                  <Field label={t("loops.canvas.field.prompt")}>
                    <TextArea minRows={3} maxRows={8} disabled={ro()} value={a().prompt} onInput={(ev) => patchSpec(n().id, { prompt: ev.currentTarget.value })} />
                  </Field>
                  <div class="lc-row">
                    <Field label={t("loops.canvas.field.role")}>
                      <Input size="sm" disabled={ro()} value={a().role} onInput={(ev) => patchSpec(n().id, { role: ev.currentTarget.value })} />
                    </Field>
                    <Field label={t("loops.canvas.field.provider")}>
                      <Input size="sm" disabled={ro()} value={a().provider} onInput={(ev) => patchSpec(n().id, { provider: ev.currentTarget.value })} />
                    </Field>
                  </div>
                  <Field label={t("loops.canvas.field.model")}>
                    <Input size="sm" disabled={ro()} value={a().model} onInput={(ev) => patchSpec(n().id, { model: ev.currentTarget.value })} />
                  </Field>
                  <Field label={t("loops.canvas.field.place")}>
                    <Select
                      aria-label={t("loops.canvas.field.place")}
                      size="sm"
                      disabled={ro()}
                      value={a().place?.kind ?? "local"}
                      options={[
                        { value: "local", label: t("loops.canvas.field.placeLocal") },
                        { value: "sandbox", label: t("loops.canvas.field.placeSandbox") },
                        ...(a().place?.kind === "server" ? [{ value: "server", label: t("loops.canvas.field.placeServer") }] : []),
                      ]}
                      onChange={(v) => v !== "server" && patchSpec(n().id, { place: { kind: v } })}
                    />
                  </Field>
                  <Field label={t("loops.canvas.field.approval")}>
                    <Select
                      aria-label={t("loops.canvas.field.approval")}
                      size="sm"
                      disabled={ro()}
                      value={a().approval ?? ""}
                      options={[{ value: "", label: t("loops.canvas.field.approvalLoop") }, ...APPROVALS.map((m) => ({ value: m, label: t(`loops.canvas.approval.${m}` as MessageKey) }))]}
                      onChange={(v) => patchSpec(n().id, { approval: v === "" ? null : v })}
                    />
                  </Field>
                  <div class="lc-row">
                    <Field label={t("loops.canvas.field.timeout")}>
                      <Input type="number" size="sm" min={1} disabled={ro()} value={a().timeoutSecs} onInput={(ev) => patchSpec(n().id, { timeoutSecs: num(ev.currentTarget.value) })} />
                    </Field>
                    <Field label={t("loops.canvas.field.tokenBudget")}>
                      <Input type="number" size="sm" min={1} disabled={ro()} value={a().tokenBudget} onInput={(ev) => patchSpec(n().id, { tokenBudget: num(ev.currentTarget.value) })} />
                    </Field>
                  </div>
                </>
              )}
            </Show>
            <Show when={spec()?.type === "script" && (spec() as Extract<NodeSpec, { type: "script" }>)}>
              {(sc) => (
                <>
                  <Field label={t("loops.canvas.field.argv")}>
                    <TextArea minRows={2} maxRows={6} disabled={ro()} value={sc().argv.join("\n")} onInput={(ev) => patchSpec(n().id, { argv: ev.currentTarget.value.split("\n").filter((l) => l !== "") })} />
                  </Field>
                  <Field label={t("loops.canvas.field.timeout")}>
                    <Input type="number" size="sm" min={1} disabled={ro()} value={sc().timeoutSecs} onInput={(ev) => patchSpec(n().id, { timeoutSecs: num(ev.currentTarget.value) })} />
                  </Field>
                </>
              )}
            </Show>
            <Show when={spec()?.type === "humanGate" && (spec() as Extract<NodeSpec, { type: "humanGate" }>)}>
              {(g) => (
                <Field label={t("loops.canvas.field.message")}>
                  <TextArea minRows={2} maxRows={6} disabled={ro()} value={g().message} onInput={(ev) => patchSpec(n().id, { message: ev.currentTarget.value })} />
                </Field>
              )}
            </Show>
            <Show when={spec()?.type === "join" && (spec() as Extract<NodeSpec, { type: "join" }>)}>
              {(j) => (
                <Field label={t("loops.canvas.field.joinMode")}>
                  <Select aria-label={t("loops.canvas.field.joinMode")} size="sm" disabled={ro()} value={j().mode} options={[{ value: "all", label: t("loops.canvas.field.joinAll") }, { value: "any", label: t("loops.canvas.field.joinAny") }]} onChange={(v) => patchSpec(n().id, { mode: v })} />
                </Field>
              )}
            </Show>
            <Show when={spec()?.type === "deliver" && (spec() as Extract<NodeSpec, { type: "deliver" }>)}>
              {(d) => (
                <>
                  <Field label={t("loops.canvas.field.deliverTitle")}>
                    <Input size="sm" disabled={ro()} value={d().title} onInput={(ev) => patchSpec(n().id, { title: ev.currentTarget.value })} />
                  </Field>
                  <Field label={t("loops.canvas.field.deliverFrom")}>
                    <Select
                      aria-label={t("loops.canvas.field.deliverFrom")}
                      size="sm"
                      disabled={ro()}
                      value={d().from}
                      placeholder={t("loops.canvas.field.noneYet")}
                      options={s.def().nodes.filter((x) => x.spec.type === "agent" || x.spec.type === "script").map((x) => ({ value: x.id, label: nodeTitle(x) }))}
                      onChange={(v) => patchSpec(n().id, { from: v })}
                    />
                  </Field>
                </>
              )}
            </Show>
            <Show when={s.overlay()?.nodes.get(n().id)}>
              {(r) => (
                <section class="lc-run-info" aria-label={t("loops.canvas.inspector.run")}>
                  <h4 class="lc-h">{t("loops.canvas.inspector.run")}</h4>
                  <p>{t(`loops.canvas.run.${r().display}` as MessageKey)} · {t("loops.canvas.run.attempt", { n: r().attempt, m: r().maxAttempts })}</p>
                  <Show when={r().error}><p>{t("loops.canvas.inspector.runError", { error: r().error ?? "" })}</p></Show>
                  <Show when={r().note}><p>{t("loops.canvas.inspector.runNote", { note: r().note ?? "" })}</p></Show>
                  <Show when={r().versions.length}><p>{t("loops.canvas.run.versions", { list: r().versions.map((v) => `v${v}`).join(", ") })}</p></Show>
                </section>
              )}
            </Show>
            <Problems flags={s.issues().byNode.get(n().id) ?? []} store={s} />
          </div>
        )}
      </Show>
      <Show when={props.onOpenStepList}>
        <button type="button" class="lc-link" onClick={() => props.onOpenStepList?.()}>{t("loops.canvas.inspector.openList")}</button>
      </Show>
    </aside>
  );
}
