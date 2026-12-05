import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { Badge, Bot, Button, Check, CircleAlert, CircleCheck, Clock, GitMerge, Icon, Menu, Pause, Play, ProgressBar, RotateCcw, SendHorizontal, ShieldCheck, Spinner, Square, SquareTerminal, type MenuEntry } from "../../ui-kit";
import type { LucideIcon } from "lucide-solid";
import { diffLines } from "../../components/chat/diffLines";
import { loopsApi } from "./api";
import { DeliverPanel } from "./DeliverPanel";
import { GateCard } from "./GateCard";
import { ScriptCard } from "./ScriptCard";
import { canDeliver, duration, isTerminal, maxAttempts, nodeLabel, pillOf, progress, returnReason, stagesOf, stateOf, tokens, versionName, waitingStep, type Pill } from "./logic";
import type { Node, NodeType, RunView as View } from "./types";

const ICONS: Record<NodeType, LucideIcon> = { agent: Bot, script: SquareTerminal, humanGate: ShieldCheck, join: GitMerge, deliver: SendHorizontal };
const PILL_TONE: Record<Pill, "neutral" | "accent" | "ok" | "warn" | "danger"> = { waiting: "neutral", ready: "neutral", running: "accent", approval: "warn", done: "ok", failed: "danger", skipped: "neutral" };

/** The run as stages ("Step topology"): every step with its state, attempt, time and tokens, its immutable results and why it ran again. */
export function RunView(props: { runId: string; onChanged?: () => void }) {
  const [view, setView] = createSignal<View | undefined>(undefined);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [selected, setSelected] = createSignal<string | undefined>(undefined);
  const [opened, setOpened] = createSignal<{ step: string; version: number; text: string; against?: { version: number; text: string } } | undefined>(undefined);
  const [compare, setCompare] = createSignal<{ step: string; versions: number[] }>({ step: "", versions: [] });
  const [menu, setMenu] = createSignal(false);
  let live = true;
  const load = async () => {
    try {
      const v = await loopsApi().run(props.runId);
      if (live) (setView(v), setError(undefined));
    } catch (e) {
      if (live) setError(String((e as { message?: string }).message ?? e));
    }
  };
  createEffect(on(() => props.runId, () => (setSelected(undefined), setOpened(undefined), setCompare({ step: "", versions: [] }), void load())));
  createEffect(() => {
    const off = loopsApi().onChanged((id) => (id === "" || id === props.runId) && void load());
    return () => (live = false, off());
  });
  const act = async (f: () => Promise<void>) => {
    try {
      await f();
      setError(undefined);
    } catch (e) {
      setError(String((e as { message?: string }).message ?? e));
    }
    await load();
    props.onChanged?.();
  };
  const def = () => view()!.def;
  const state = () => view()!.state;
  const stages = createMemo(() => (view() ? stagesOf(def(), undefined) : []));
  const prog = createMemo(() => (view() ? progress(def(), state()) : { done: 0, total: 0, ratio: 0 }));
  const status = () => state().status;
  const waiting = () => (view() ? waitingStep(def(), state()) : undefined);
  const byId = (id: string): Node => def().nodes.find((n) => n.id === id)!;
  const tokenPct = () => (state().budget.maxTokens ? (state().tokensUsed / state().budget.maxTokens!) * 100 : 0);
  const timePct = () => (state().budget.maxSeconds ? (state().elapsedMs / 1000 / state().budget.maxSeconds!) * 100 : 0);
  const open = async (step: string, version: number) => {
    try {
      const text = await loopsApi().deliverable(props.runId, step, version);
      setOpened({ step, version, text });
      setSelected(step);
    } catch (e) {
      setError(String((e as { message?: string }).message ?? e));
    }
  };
  const toggleCompare = async (step: string, version: number) => {
    const cur = compare().step === step ? compare().versions : [];
    const next = cur.includes(version) ? cur.filter((v) => v !== version) : [...cur, version].slice(-2);
    setCompare({ step, versions: next });
    if (next.length === 2) {
      const [a, b] = [...next].sort((x, y) => x - y);
      try {
        const [ta, tb] = await Promise.all([loopsApi().deliverable(props.runId, step, a), loopsApi().deliverable(props.runId, step, b)]);
        setOpened({ step, version: b, text: tb, against: { version: a, text: ta } });
      } catch (e) {
        setError(String((e as { message?: string }).message ?? e));
      }
    }
  };
  const jump = () => {
    const w = view()?.needsYou[0];
    const el = w ? document.getElementById(w.kind === "gate" ? `loops-gate-${w.requestId}` : `loops-script-${w.hash}`) : document.getElementById("loops-deliver");
    el?.scrollIntoView?.({ block: "nearest" });
    (el?.querySelector<HTMLElement>("[data-primary], button") ?? el)?.focus?.({ preventScroll: true });
  };
  const rerunEntries = (): MenuEntry[] => def().nodes.map((n) => ({ label: t("loops.run.rerunFrom", { name: nodeLabel(n) }), icon: RotateCcw, onSelect: () => void act(() => loopsApi().rerunFrom(props.runId, n.id)) }));

  return (
    <div class="loops-run" data-testid="loops-run">
      <Show when={view()} fallback={<Show when={error()} fallback={<Spinner />}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>}>
        {(v) => (
          <>
            <header class="loops-run__head">
              <div>
                <h2 class="loops-title">{v().meta.name}</h2>
                <p class="loops-hint">{t("loops.run.sub", { repo: v().meta.repoId, id: v().state.runId, mode: t(`loops.mode.${state().runMode}` as MessageKey) })}</p>
              </div>
              <span class="loops-spacer" />
              <span data-testid="loops-run-status"><Badge tone={status().state === "done" ? "ok" : status().state === "failed" ? "danger" : status().state === "paused" ? "warn" : status().state === "cancelled" ? "neutral" : "accent"}>{t(`loops.status.${status().state}` as MessageKey)}</Badge></span>
              <Show when={!isTerminal(status())}>
                <Show when={status().state === "paused" || !v().driving} fallback={<Button size="sm" variant="secondary" icon={Pause} onClick={() => void act(() => loopsApi().pause(props.runId))}>{t("loops.run.pause")}</Button>}>
                  <Button size="sm" variant="secondary" icon={Play} onClick={() => void act(() => loopsApi().resume(props.runId))}>{status().state === "paused" ? t("loops.run.resume") : t("loops.run.continue")}</Button>
                </Show>
                <Button size="sm" variant="secondary" icon={Square} onClick={() => void act(() => loopsApi().cancel(props.runId))}>{t("loops.run.cancel")}</Button>
              </Show>
              <Menu open={menu()} onOpenChange={setMenu} items={rerunEntries()} aria-label={t("loops.run.rerunMenu")} trigger={(p) => <Button size="sm" variant="ghost" icon={RotateCcw} disabled={v().state.delivering !== null || status().state === "cancelled"} {...p}>{t("loops.run.rerun")}</Button>} />
            </header>

            <Show when={error() || v().error}>{(e) => <p class="loops-error" role="alert">{e()}</p>}</Show>
            <Show when={status().state === "failed"}>
              <p class="loops-error" role="status" data-testid="loops-failed">{t(`loops.failed.${(status() as { reason: string }).reason}` as MessageKey, { node: (status() as { node: string | null }).node ?? "" })}</p>
            </Show>

            <section class="loops-meters" aria-label={t("loops.run.progress")}>
              <div class="loops-meter"><span>{t("loops.run.steps", { done: prog().done, total: prog().total })}</span><ProgressBar size="sm" value={prog().ratio * 100} aria-label={t("loops.run.progress")} tone={status().state === "failed" ? "danger" : "accent"} /></div>
              <div class="loops-meter"><span><Icon icon={Clock} size={12} /> {duration(state().elapsedMs)}{state().budget.maxSeconds ? ` / ${duration(state().budget.maxSeconds! * 1000)}` : ""}</span><ProgressBar size="sm" value={timePct()} aria-label={t("loops.run.time")} tone={timePct() > 85 ? "warn" : "accent"} /></div>
              <div class="loops-meter"><span>{t("loops.run.tokens", { used: tokens(state().tokensUsed), max: state().budget.maxTokens ? tokens(state().budget.maxTokens!) : "-" })}</span><ProgressBar size="sm" value={tokenPct()} aria-label={t("loops.run.tokensAria")} tone={tokenPct() > 85 ? "warn" : "accent"} /></div>
            </section>

            <Show when={v().needsYou.length || waiting()}>
              <div class="loops-needs" role="status" data-testid="loops-needs">
                <Icon icon={CircleAlert} size={16} />
                <span>{t("loops.needs.waiting", { step: nodeLabel(byId(v().needsYou[0]?.nodeId ?? waiting() ?? def().nodes[0].id)) })}</span>
                <Button size="sm" variant="secondary" onClick={jump}>{t("loops.needs.jump")}</Button>
              </div>
            </Show>

            <For each={v().needsYou}>
              {(g) => g.kind === "script" ? (
                <ScriptCard item={g} title={nodeLabel(byId(g.nodeId))} onAnswer={(allow) => act(() => loopsApi().answerScript(g.hash, allow))} />
              ) : (
                <GateCard item={g} title={nodeLabel(byId(g.nodeId))} onOpen={(s, ver) => void open(s, ver)} onAnswer={(approve, note) => act(() => loopsApi().answerGate(g.requestId, approve, note || undefined))} />
              )}
            </For>

            <section class="loops-topology" aria-label={t("loops.topology.title")} data-testid="loops-topology">
              <h3 class="loops-h">{t("loops.topology.title")}</h3>
              <ol class="loops-stages" style={{ "--stages": String(stages().length) }}>
                <For each={stages()}>
                  {(stage) => (
                    <li class="loops-stage" aria-label={t("loops.topology.stage", { n: stage.index + 1 })}>
                      <span class="loops-stage__label">{t("loops.topology.stage", { n: stage.index + 1 })}</span>
                      <For each={stage.nodes}>
                        {(id) => {
                          const n = () => byId(id);
                          const s = () => stateOf(state(), id);
                          const pill = () => pillOf(s().status);
                          const why = () => returnReason(state(), id);
                          return (
                            <div class="loops-card" data-status={s().status} data-selected={selected() === id ? "" : undefined} data-testid={`loops-step-${id}`}>
                              <button type="button" class="loops-card__main" aria-pressed={selected() === id} onClick={() => setSelected(selected() === id ? undefined : id)}>
                                <Icon icon={ICONS[n().spec.type]} size={16} />
                                <span class="loops-card__title">{nodeLabel(n())}</span>
                                <span data-testid={`loops-pill-${id}`}>
                                  <Badge tone={PILL_TONE[pill()]} size="sm">
                                    <Show when={pill() === "running"}><Spinner size={12} /></Show>
                                    <Show when={pill() === "done"}><Icon icon={CircleCheck} size={12} /></Show>
                                    {t(`loops.pill.${pill()}` as MessageKey)}
                                  </Badge>
                                </span>
                              </button>
                              <div class="loops-card__meta">
                                <Show when={n().spec.type === "agent" || n().spec.type === "script"}>
                                  <span title={t("loops.topology.attemptTip")}>{t("loops.topology.attempt", { n: Math.max(1, s().attempts), m: maxAttempts(def(), id) })}</span>
                                </Show>
                                <Show when={s().durationMs > 0}><span>{duration(s().durationMs)}</span></Show>
                                <Show when={s().tokens > 0}><span>{t("loops.topology.tokens", { n: tokens(s().tokens) })}</span></Show>
                              </div>
                              <Show when={s().versions.length}>
                                <div class="loops-card__versions" role="group" aria-label={t("loops.versions.title", { name: nodeLabel(n()) })}>
                                  <For each={s().versions}>{(ver) => <button type="button" class="loops-ver" data-open={opened()?.step === id && opened()?.version === ver.version ? "" : undefined} title={ver.summary.split("\n")[0]} aria-label={t("loops.versions.openOne", { v: versionName(ver), name: nodeLabel(n()) })} onClick={() => void open(id, ver.version)}>{versionName(ver)}</button>}</For>
                                </div>
                              </Show>
                              <Show when={why()}>
                                {(r) => <p class="loops-card__why" title={r().text}><RotateCcw size={11} aria-hidden="true" /> {t("loops.topology.returned", { from: r().from })}: {r().text.split("\n")[0].slice(0, 120)}</p>}
                              </Show>
                              <Show when={s().error}>{(e) => <p class="loops-card__err">{e()}</p>}</Show>
                            </div>
                          );
                        }}
                      </For>
                    </li>
                  )}
                </For>
              </ol>
            </section>

            <Show when={selected()}>
              {(id) => (
                <section class="loops-detail" aria-label={t("loops.detail.title", { name: nodeLabel(byId(id())) })} data-testid="loops-detail">
                  <h3 class="loops-h">{nodeLabel(byId(id()))}<span class="loops-spacer" /><Button size="sm" variant="ghost" icon={RotateCcw} disabled={v().state.delivering !== null || status().state === "cancelled"} onClick={() => void act(() => loopsApi().rerunFrom(props.runId, id()))}>{t("loops.run.rerunFrom", { name: nodeLabel(byId(id())) })}</Button></h3>
                  <Show when={stateOf(state(), id()).note}>{(n) => <p class="loops-hint">{t("loops.detail.note", { note: n() })}</p>}</Show>
                  <Show when={stateOf(state(), id()).versions.length} fallback={<p class="loops-hint">{t("loops.versions.none")}</p>}>
                    <ul class="loops-versions" role="list">
                      <For each={stateOf(state(), id()).versions}>
                        {(ver) => (
                          <li>
                            <strong>{versionName(ver)}</strong> <span class="loops-hint">{new Date(ver.createdMs).toISOString().slice(11, 16)} · {ver.bytes} B · <code title={ver.hash}>{ver.hash.slice(0, 8)}</code></span>
                            <Button size="sm" variant="ghost" onClick={() => void open(id(), ver.version)}>{t("loops.versions.open")}</Button>
                            <Button size="sm" variant="ghost" aria-pressed={compare().step === id() && compare().versions.includes(ver.version)} onClick={() => void toggleCompare(id(), ver.version)}>{t("loops.versions.compare")}</Button>
                          </li>
                        )}
                      </For>
                    </ul>
                    <Show when={compare().step === id() && compare().versions.length === 1}><p class="loops-hint">{t("loops.versions.pickOther")}</p></Show>
                  </Show>
                  <Show when={opened()?.step === id() ? opened() : undefined}>
                    {(o) => (
                      <div class="loops-viewer" data-testid="loops-viewer">
                        <p class="loops-hint">{o().against ? t("loops.versions.comparing", { a: `v${o().against!.version}`, b: `v${o().version}` }) : t("loops.versions.showing", { v: `v${o().version}` })}</p>
                        <Show when={o().against} fallback={<pre class="loops-pre ui-mono ui-selectable">{o().text}</pre>}>
                          <pre class="loops-pre loops-diff ui-mono" aria-label={t("loops.versions.diff")}>
                            <For each={diffLines(o().against!.text, o().text)}>{(l) => <span class="loops-diff__line" data-kind={l.kind}>{l.kind === "add" ? "+ " : l.kind === "del" ? "- " : "  "}{l.text}{"\n"}</span>}</For>
                          </pre>
                        </Show>
                      </div>
                    )}
                  </Show>
                </section>
              )}
            </Show>

            <DeliverPanel view={v()} canDeliver={canDeliver(def(), state())} onDone={() => void load().then(() => props.onChanged?.())} />
          </>
        )}
      </Show>
    </div>
  );
}

export { Check };
