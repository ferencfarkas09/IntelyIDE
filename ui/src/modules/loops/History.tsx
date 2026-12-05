import { createMemo, createSignal } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { Badge, EmptyState, History as HistoryIcon } from "../../ui-kit";
import { DataGrid, type GridColumn, type GridSort } from "../../ui-kit/DataGrid";
import { duration, tokens } from "./logic";
import type { RunRow } from "./types";

const TONE = { running: "accent", paused: "warn", done: "ok", failed: "danger", cancelled: "neutral" } as const;

/** Every run, newest first, as a table: sortable columns, one row per run, Enter or a click opens it. */
export function History(props: { rows: RunRow[]; selected?: string; onOpen: (runId: string) => void }) {
  const [sort, setSort] = createSignal<GridSort | null>({ column: "started", dir: -1 });
  const rows = createMemo(() => {
    const s = sort();
    const list = [...props.rows];
    if (!s) return list;
    const key: Record<string, (r: RunRow) => string | number> = {
      loop: (r) => r.name.toLowerCase(),
      repo: (r) => r.repoId,
      status: (r) => r.status.state,
      started: (r) => r.startedMs,
      time: (r) => r.elapsedMs,
      tokens: (r) => r.tokensUsed,
    };
    const f = key[s.column] ?? key.started;
    return list.sort((a, b) => (f(a) < f(b) ? -s.dir : f(a) > f(b) ? s.dir : 0));
  });
  const columns: GridColumn<RunRow>[] = [
    { id: "loop", title: t("loops.history.loop"), width: 220, sortable: true, cell: (r) => <span class="loops-hist__name">{r.name}</span>, text: (r) => r.name },
    { id: "repo", title: t("loops.history.repo"), width: 120, sortable: true, cell: (r) => <code class="loops-mono">{r.repoId}</code>, text: (r) => r.repoId },
    { id: "status", title: t("loops.history.status"), width: 130, sortable: true, cell: (r) => <Badge tone={TONE[r.status.state]} size="sm">{t(`loops.status.${r.status.state}` as MessageKey)}</Badge>, text: (r) => t(`loops.status.${r.status.state}` as MessageKey) },
    { id: "started", title: t("loops.history.started"), width: 150, sortable: true, cell: (r) => <span>{new Date(r.startedMs).toISOString().slice(0, 16).replace("T", " ")}</span>, text: (r) => new Date(r.startedMs).toISOString() },
    { id: "time", title: t("loops.history.time"), width: 90, sortable: true, align: "end", cell: (r) => <span>{duration(r.elapsedMs)}</span>, text: (r) => duration(r.elapsedMs) },
    { id: "tokens", title: t("loops.history.tokens"), width: 90, sortable: true, align: "end", cell: (r) => <span>{tokens(r.tokensUsed)}</span>, text: (r) => tokens(r.tokensUsed) },
  ];
  return (
    <div class="loops-history" data-testid="loops-history">
      {props.rows.length === 0 ? (
        <EmptyState icon={HistoryIcon} title={t("loops.history.empty")} description={t("loops.history.emptyDesc")} />
      ) : (
        <DataGrid<RunRow> label={t("loops.history.title")} columns={columns} rows={rows()} rowKey={(r) => r.runId} sort={sort()} onSort={setSort} onActivate={(r) => props.onOpen(r.runId)} />
      )}
    </div>
  );
}
