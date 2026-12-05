import { For, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { Badge, CircleAlert, CircleCheck, Icon, TriangleAlert } from "../../ui-kit";
import type { IssueView, ReportView } from "./types";

/** The message of an issue: the translated sentence of its code when there is one, else the engine's own (English) sentence. */
export function issueText(i: IssueView): string {
  const key = `loops.issue.${i.issue.code}` as MessageKey;
  const params: Record<string, string> = {};
  for (const [k, v] of Object.entries(i.issue)) if (typeof v === "string" || typeof v === "number") params[k] = String(v);
  params.nodes = i.nodeIds.join(", ");
  params.edges = i.edgeIds.join(", ");
  const text = t(key, params);
  // a key that is not in the catalogue comes back as the key itself
  return text === key ? i.message : text;
}

export interface ValidationPanelProps {
  report: ReportView | undefined;
  /** The step or edge an issue points at was chosen (the editor selects the step; the canvas will select both). */
  onSelect?: (target: { nodeId?: string; edgeId?: string }) => void;
  /** Ids the person selected now: their issues are marked. */
  selected?: string;
  pending?: boolean;
}

/** Live validation of the loop as the engine states it. Reused by the canvas later: it only needs a report and a way to select. */
export function ValidationPanel(props: ValidationPanelProps) {
  const all = () => [...(props.report?.errors ?? []), ...(props.report?.warnings ?? [])];
  const row = (i: IssueView) => (
    <li class="loops-issue" data-severity={i.severity} data-selected={props.selected && (i.nodeIds.includes(props.selected) || i.edgeIds.includes(props.selected)) ? "" : undefined}>
      <Icon icon={i.severity === "error" ? CircleAlert : TriangleAlert} size={14} />
      <span class="loops-issue__text">{issueText(i)}</span>
      <span class="loops-issue__ids">
        <For each={i.nodeIds}>{(id) => <button type="button" class="loops-idlink" onClick={() => props.onSelect?.({ nodeId: id })} title={t("loops.valid.goStep", { id })}>{id}</button>}</For>
        <For each={i.edgeIds}>{(id) => <button type="button" class="loops-idlink" data-edge="" onClick={() => props.onSelect?.({ edgeId: id, nodeId: i.nodeIds[0] })} title={t("loops.valid.goEdge", { id })}>{id}</button>}</For>
      </span>
    </li>
  );
  return (
    <section class="loops-valid" aria-label={t("loops.valid.title")} aria-busy={props.pending ? "true" : undefined} data-testid="loops-validation">
      <h3 class="loops-h">
        {t("loops.valid.title")}
        <Show when={props.report}>
          {(r) => (
            <>
              <Badge tone={r().errors.length ? "danger" : "ok"} numeric>{t("loops.valid.errors", { n: r().errors.length })}</Badge>
              <Show when={r().warnings.length}>
                <Badge tone="warn" numeric>{t("loops.valid.warnings", { n: r().warnings.length })}</Badge>
              </Show>
            </>
          )}
        </Show>
      </h3>
      <Show when={props.report?.ok && all().length === 0}>
        <p class="loops-valid__ok"><Icon icon={CircleCheck} size={14} /> {t("loops.valid.ok")}</p>
      </Show>
      <ul class="loops-issues" role="list">
        <For each={all()}>{row}</For>
      </ul>
    </section>
  );
}
