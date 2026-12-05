import { createMemo, For, onMount, Show } from "solid-js";
import { Dynamic } from "solid-js/web";
import { t, fmt } from "../../i18n";
import { Badge, EmptyState, FileText, Icon, IconButton, MiddleEllipsis, ProgressBar, Skeleton, toast, TriangleAlert } from "../../ui-kit";
import { Copy } from "../../ui-kit/icons";
import { cockpitSlots } from "../../platform/cockpitSlots";
import { loadRunLog, runLog } from "../inspector/runEvents";
import { buildCockpit, estimateTokens, type Compaction, type CockpitWarning } from "./cockpit";
import { tokens, usd } from "./format";
import "./history.css";

const SOURCE_KEY = { reported: "cockpit.source.reported", estimated: "cockpit.source.estimated", unknown: "cockpit.source.unknown" } as const;
const BASIS_KEY = { billed: "cockpit.basis.billed", estimated: "cockpit.basis.estimated", subscription: "cockpit.basis.subscription", included: "cockpit.basis.included", unknown: "cockpit.basis.unknown" } as const;

const whoText = (who: string): string => who.split(", ").map((x) => (x === "lead" ? t("cockpit.lead") : x)).join(", ");

const copyPath = async (path: string) => {
  try {
    await navigator.clipboard.writeText(path);
    toast.show({ tone: "ok", title: t("cockpit.path.copied"), description: path });
  } catch {
    toast.show({ tone: "danger", title: t("editor.act.copyFail"), description: t("editor.act.noClipboard") });
  }
};

const warningText = (w: CockpitWarning): string => {
  switch (w.kind) {
    case "contextHigh":
      return t("cockpit.warn.contextHigh", w.params);
    case "contextCritical":
      return t("cockpit.warn.contextCritical", w.params);
    case "contextOver":
      return t("cockpit.warn.contextOver", { used: tokens(Number(w.params.used)), size: tokens(Number(w.params.size)) });
    case "repeatedReads":
      return t("cockpit.warn.repeatedReadsTokens", { ...w.params, who: whoText(String(w.params.who ?? "")), tokens: tokens(Number(w.params.tokens)) });
    default:
      return t("cockpit.warn.noUsage");
  }
};

/** What one run's context holds: the window fill, usage and cost per turn and per tool, files and attachments, warnings. */
export default function CockpitView(props: { runId: string; model?: string }) {
  onMount(() => void loadRunLog(props.runId));
  const log = () => runLog(props.runId);
  const cockpit = createMemo(() => buildCockpit(log()?.events ?? [], props.model));
  const ctx = () => cockpit().context;
  const tone = () => ((ctx().fraction ?? 0) >= 0.95 ? "danger" : (ctx().fraction ?? 0) >= 0.8 ? "warn" : "accent");
  const percent = () => Math.round((ctx().fraction ?? 0) * 100);
  // What the headline says: a reported size is exact, an estimate is labelled one, an impossible one is called a data problem.
  const fillText = () => {
    const c = ctx();
    if (c.over) return t("cockpit.fillOver", { used: tokens(c.used), size: tokens(c.size) });
    if (c.source === "estimated") return c.fraction !== undefined ? t("cockpit.fillEstimateWindow", { used: tokens(c.used), size: tokens(c.size), percent: percent() }) : t("cockpit.fillEstimate", { used: tokens(c.used) });
    if (c.fraction === undefined) return t("cockpit.fillReportedNoWindow", { used: tokens(c.used) });
    return t("cockpit.fill", { used: tokens(c.used), size: tokens(c.size), percent: percent() });
  };
  const windowText = () => {
    const c = ctx();
    if (c.size === undefined) return t("cockpit.windowUnknown");
    return t(c.sizeSource === "reported" ? "cockpit.windowReported" : "cockpit.windowModel", { size: tokens(c.size) });
  };
  const compactionText = (c: Compaction) => {
    const p = { turn: c.turn, before: tokens(c.before), after: tokens(c.after) };
    if (c.before !== undefined && c.after !== undefined) return t("cockpit.compaction.item", p);
    if (c.after !== undefined) return t("cockpit.compaction.itemNoBefore", p);
    if (c.before !== undefined) return t("cockpit.compaction.itemPending", p);
    return t("cockpit.compaction.itemUnknown", p);
  };
  const maxTurn = () => Math.max(1, ...cockpit().turns.map((x) => (x.inputTokens ?? 0) + (x.outputTokens ?? 0)));

  return (
    <div class="cp" data-run={props.runId}>
      <Show when={log()?.status === "expired"}>
        <EmptyState size="sm" icon={FileText} title={t("cockpit.expired.title")} description={t("cockpit.expired.desc")} />
      </Show>
      <Show when={log()?.status === "error"}>
        <EmptyState size="sm" tone="danger" icon={TriangleAlert} title={t("cockpit.error")} description={log()?.error} />
      </Show>
      <Show when={!log() || log()!.status === "loading"}>
        <Skeleton height={64} />
      </Show>
      <Show when={log()?.status === "ready"}>
        <section class="cp__card" aria-label={t("cockpit.window")}>
          <div class="cp__head">
            <h3 class="cp__title">{t("cockpit.window")}</h3>
            <Badge size="sm" tone={ctx().source === "reported" ? "ok" : ctx().source === "estimated" ? "info" : "neutral"} title={t(SOURCE_KEY[ctx().source])}>
              {ctx().source === "reported" ? t("cockpit.sourceShort.reported") : ctx().source === "estimated" ? t("cockpit.sourceShort.estimated") : t("cockpit.sourceShort.unknown")}
            </Badge>
          </div>
          <Show when={ctx().used !== undefined} fallback={<p class="cp__muted">{cockpit().compactions.length ? t("cockpit.afterCompact") : t("cockpit.source.unknown")}</p>}>
            <Show when={ctx().fraction !== undefined && !ctx().over} fallback={<p class="cp__big ui-tnum">{fillText()}</p>}>
              <ProgressBar aria-label={t("cockpit.windowAria")} value={(ctx().fraction ?? 0) * 100} tone={tone()} />
              <p class="cp__big ui-tnum">{fillText()}</p>
            </Show>
            <Show when={ctx().over}><p class="cp__muted" role="note">{t("cockpit.over.note")}</p></Show>
            <p class="cp__muted">{t(SOURCE_KEY[ctx().source])}</p>
          </Show>
          <p class="cp__muted ui-tnum">{windowText()}</p>
        </section>

        <Show when={cockpit().compactions.length}>
          <section class="cp__card" aria-label={t("cockpit.compaction.title")}>
            <h3 class="cp__title">{t("cockpit.compaction.title")}</h3>
            <ul class="cp__files">
              <For each={cockpit().compactions}>{(c) => <li class="cp__compact ui-tnum" data-seq={c.seq}>{compactionText(c)}</li>}</For>
            </ul>
          </section>
        </Show>

        <For each={cockpitSlots("context")}>{(slot) => <Dynamic component={slot.component} runId={props.runId} data={cockpit()} />}</For>

        <Show when={cockpit().warnings.length}>
          <ul class="cp__warns" aria-label={t("cockpit.warnings")}>
            <For each={cockpit().warnings}>
              {(w) => (
                <li class="cp__warn" data-kind={w.kind}>
                  <Icon icon={TriangleAlert} size={14} />
                  <span class="cp__warn-text">{warningText(w)}</span>
                  <For each={cockpitSlots("warning")}>{(slot) => <Dynamic component={slot.component} runId={props.runId} data={cockpit()} warning={w} />}</For>
                </li>
              )}
            </For>
          </ul>
        </Show>

        <section class="cp__card" aria-label={t("cockpit.usage.title")}>
          <h3 class="cp__title">{t("cockpit.usage.title")}</h3>
          <Show when={cockpit().totals} fallback={<p class="cp__muted">{t("cockpit.warn.noUsage")}</p>}>
            {(u) => (
              <>
                <dl class="cp__tiles">
                  <div><dt>{t("cockpit.usage.input")}</dt><dd class="ui-tnum">{tokens(u().inputTokens)}</dd></div>
                  <div><dt>{t("cockpit.usage.output")}</dt><dd class="ui-tnum">{tokens(u().outputTokens)}</dd></div>
                  <div><dt>{t("cockpit.usage.cache")}</dt><dd class="ui-tnum">{tokens(u().cacheRead)}</dd></div>
                  <div><dt>{t("cockpit.usage.cost")}</dt><dd class="ui-tnum">{usd(u().costUsd)}</dd></div>
                </dl>
                <p class="cp__muted">{t("cockpit.usage.note", { basis: t(BASIS_KEY[u().basis] ?? "cockpit.basis.unknown"), model: u().model })}</p>
                <For each={cockpitSlots("usage")}>{(slot) => <Dynamic component={slot.component} runId={props.runId} data={cockpit()} />}</For>
              </>
            )}
          </Show>
        </section>

        <section class="cp__card" aria-label={t("cockpit.turns.title")}>
          <h3 class="cp__title">{t("cockpit.turns.title")}</h3>
          <Show when={cockpit().turns.length} fallback={<p class="cp__muted">{t("cockpit.turns.none")}</p>}>
            <table class="cp__table">
              <thead>
                <tr>
                  <th scope="col">{t("cockpit.col.turn")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.tools")}</th>
                  <th scope="col">{t("cockpit.col.tokens")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.cost")}</th>
                </tr>
              </thead>
              <tbody>
                <For each={cockpit().turns}>
                  {(turn) => (
                    <tr>
                      <th scope="row" class="ui-tnum">{turn.index}</th>
                      <td class="cp__num ui-tnum">{turn.tools}</td>
                      <td>
                        <span class="cp__bar" aria-hidden="true"><span style={{ width: `${(((turn.inputTokens ?? 0) + (turn.outputTokens ?? 0)) / maxTurn()) * 100}%` }} /></span>
                        <span class="cp__bar-label ui-tnum">{t("cockpit.inOut", { input: tokens(turn.inputTokens), output: tokens(turn.outputTokens) })}</span>
                      </td>
                      <td class="cp__num ui-tnum">{usd(turn.costUsd)}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </Show>
        </section>

        <section class="cp__card" aria-label={t("cockpit.tools.title")}>
          <h3 class="cp__title">{t("cockpit.tools.title")}</h3>
          <Show when={cockpit().tools.length} fallback={<p class="cp__muted">{t("cockpit.tools.none")}</p>}>
            <table class="cp__table">
              <thead>
                <tr>
                  <th scope="col">{t("cockpit.col.tool")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.calls")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.errors")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.estTokens")}</th>
                  <th scope="col" class="cp__num">{t("cockpit.col.estCost")}</th>
                </tr>
              </thead>
              <tbody>
                <For each={cockpit().tools}>
                  {(tool) => (
                    <tr>
                      <th scope="row" class="ui-mono">{tool.name}</th>
                      <td class="cp__num ui-tnum">{tool.calls}</td>
                      <td class="cp__num ui-tnum">{tool.errors || "–"}</td>
                      <td class="cp__num ui-tnum">{tokens(tool.estTokens)}</td>
                      <td class="cp__num ui-tnum">{usd(tool.estCostUsd)}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
            <p class="cp__muted">{t("cockpit.tools.note")}</p>
          </Show>
        </section>

        <section class="cp__card" aria-label={t("cockpit.files.title")}>
          <h3 class="cp__title">{t("cockpit.files.title")}</h3>
          <Show when={cockpit().files.length} fallback={<p class="cp__muted">{t("cockpit.files.none")}</p>}>
            <ul class="cp__files">
              <For each={cockpit().files}>
                {(f) => (
                  <li class="cp__file">
                    <details class="cp__fdet">
                      <summary class="cp__fsum" title={f.path} aria-label={t("cockpit.path.toggle", { path: f.path })}>
                        <MiddleEllipsis class="cp__path ui-mono" text={f.path} />
                        <Show when={f.reads}><Badge size="sm" tone="info" numeric>{t("cockpit.reads", { n: f.reads })}</Badge></Show>
                        <Show when={f.edits}><Badge size="sm" tone="accent" numeric>{t("cockpit.edits", { n: f.edits })}</Badge></Show>
                      </summary>
                      <div class="cp__fbody">
                        <code class="cp__full ui-mono">{f.path}</code>
                        <IconButton icon={Copy} size="sm" variant="ghost" label={t("cockpit.path.copy")} onClick={() => void copyPath(f.path)} />
                        <Show when={f.reads}>
                          <p class="cp__muted">{t("cockpit.readBy", { who: whoText(f.readers.join(", ")) })} · {t("cockpit.readTokens", { n: tokens(estimateTokens(f.readChars)) })}</p>
                        </Show>
                      </div>
                    </details>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </section>

        <section class="cp__card" aria-label={t("cockpit.attachments.title")}>
          <h3 class="cp__title">{t("cockpit.attachments.title")}</h3>
          <Show when={cockpit().attachments.length} fallback={<p class="cp__muted">{t("cockpit.attachments.none")}</p>}>
            <ul class="cp__files">
              <For each={cockpit().attachments}>
                {(a) => (
                  <li class="cp__file">
                    <span class="cp__path ui-truncate" title={a.name}>{a.name}</span>
                    <Badge size="sm" tone="neutral">{a.kind}</Badge>
                    <span class="cp__muted ui-tnum">{fmt.number(Math.max(1, Math.round(a.size / 1024)))} KB</span>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </section>
      </Show>
    </div>
  );
}
