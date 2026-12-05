import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import { Badge, Button, EmptyState, FileJson, Icon, ListChecks, Play, Plus, Save, Tabs, toast, Trash2 } from "../../ui-kit";
import { loopsApi } from "./api";
import { Editor } from "./Editor";
import { History } from "./History";
import { ImportDialog } from "./ImportDialog";
import { emptyLoop, uniqueId } from "./logic";
import { NewLoopDialog } from "./NewLoopDialog";
import { RunView } from "./RunView";
import { StartDialog } from "./StartDialog";
import { followRuns, loopsInbox, refreshRuns, runRows } from "./store";
import type { LoopDef, ReportView } from "./types";
import "./loops.css";

type View = "design" | "runs" | "history";

/** The Loops tool window: design a loop as an ordered list of steps, follow its runs, answer its gates, deliver its result. */
export default function LoopsTab() {
  const [view, setView] = createSignal<View>("design");
  const [def, setDef] = createSignal<LoopDef | undefined>(undefined);
  const [saved, setSaved] = createSignal<string | undefined>(undefined);
  const [dirty, setDirty] = createSignal(false);
  const [selected, setSelected] = createSignal<string | undefined>(undefined);
  const [report, setReport] = createSignal<ReportView | undefined>(undefined);
  const [pending, setPending] = createSignal(false);
  const [dialog, setDialog] = createSignal<"new" | "import" | "start" | undefined>(undefined);
  const [run, setRun] = createSignal<string | undefined>(undefined);
  const [library, { refetch }] = createResource(async () => {
    try {
      return await loopsApi().list();
    } catch {
      return { loops: [], broken: [] };
    }
  });

  onMount(() => onCleanup(followRuns()));
  // the first run in the list is shown when the Runs view opens
  createEffect(on([view, runRows], () => view() === "runs" && !run() && runRows().length && setRun(runRows()[0].runId)));

  // live validation: the backend answers, the newest answer wins
  let ticket = 0;
  createEffect(
    on(def, (d) => {
      if (!d) return setReport(undefined);
      const mine = ++ticket;
      setPending(true);
      const timer = setTimeout(async () => {
        try {
          const r = await loopsApi().validate(d);
          if (mine === ticket) setReport(r);
        } catch {
          /* keep the last report */
        } finally {
          if (mine === ticket) setPending(false);
        }
      }, 120);
      onCleanup(() => clearTimeout(timer));
    }),
  );

  const edit = (next: LoopDef) => (setDef(next), setDirty(true));
  const openDef = (d: LoopDef, isSaved: boolean) => {
    setDef(d);
    setSaved(isSaved ? d.id : undefined);
    setDirty(!isSaved);
    setSelected(d.nodes[0]?.id);
    setView("design");
    setDialog(undefined);
  };
  const pick = (d: LoopDef | undefined) => {
    const taken = (library()?.loops ?? []).map((l) => l.id);
    const base = d ? { ...d, id: uniqueId(d.id, taken) } : emptyLoop(taken);
    openDef(base, false);
  };
  const save = async () => {
    const d = def();
    if (!d) return;
    try {
      await loopsApi().save(d, saved() === d.id);
      setSaved(d.id);
      setDirty(false);
      toast.success(t("loops.toast.saved"));
      void refetch();
    } catch (e) {
      toast.error(t("loops.toast.saveFailed"), String((e as { message?: string }).message ?? e));
    }
  };
  const load = async (id: string) => {
    try {
      openDef(await loopsApi().load(id), true);
    } catch (e) {
      toast.error(t("loops.toast.loadFailed"), String((e as { message?: string }).message ?? e));
    }
  };
  const remove = async (id: string) => {
    try {
      await loopsApi().remove(id);
      if (saved() === id) (setSaved(undefined), setDirty(true));
      void refetch();
    } catch (e) {
      toast.error(t("loops.toast.deleteFailed"), String((e as { message?: string }).message ?? e));
    }
  };
  const canStart = createMemo(() => !!def() && !!report()?.ok && !dirty());
  const tabs = createMemo(() => [
    { value: "design" as const, label: t("loops.tab.design") },
    { value: "runs" as const, label: <>{t("loops.tab.runs")}{loopsInbox().length ? <Badge tone="warn" size="sm" numeric>{loopsInbox().length}</Badge> : null}</> },
    { value: "history" as const, label: t("loops.tab.history") },
  ]);

  return (
    <div class="loops" data-testid="loops-tab">
      <header class="loops-bar">
        <h2 class="loops-title"><Icon icon={ListChecks} size={16} /> {t("loops.name")}</h2>
        <Tabs<View> items={tabs()} value={view()} onChange={setView} aria-label={t("loops.tabs")} />
        <span class="loops-spacer" />
        <Button size="sm" variant="secondary" icon={Plus} onClick={() => setDialog("new")}>{t("loops.new.button")}</Button>
        <Button size="sm" variant="ghost" icon={FileJson} onClick={() => setDialog("import")}>{t("loops.import.button")}</Button>
      </header>

      <Show when={view() === "design"}>
        <div class="loops-design">
          <nav class="loops-library" aria-label={t("loops.library.title")}>
            <h3 class="loops-h2">{t("loops.library.title")}</h3>
            <Show when={library()?.loops.length} fallback={<p class="loops-hint">{t("loops.library.empty")}</p>}>
              <ul role="list" class="loops-plain">
                <For each={library()?.loops}>
                  {(l) => (
                    <li class="loops-lib" data-current={saved() === l.id ? "" : undefined}>
                      <button type="button" class="loops-lib__open" onClick={() => void load(l.id)} aria-current={saved() === l.id ? "true" : undefined}>
                        <span>{l.name || l.id}</span><span class="loops-hint">{t("loops.library.steps", { n: l.nodes })}</span>
                      </button>
                      <button type="button" class="loops-lib__del" aria-label={t("loops.library.delete", { name: l.name || l.id })} onClick={() => void remove(l.id)}><Icon icon={Trash2} size={14} /></button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </nav>
          <div class="loops-design__main">
            <Show when={def()} fallback={<EmptyState icon={ListChecks} title={t("loops.design.empty")} description={t("loops.design.emptyDesc")} action={<Button variant="primary" icon={Plus} onClick={() => setDialog("new")}>{t("loops.new.button")}</Button>} />}>
              {(d) => (
                <>
                  <div class="loops-actions">
                    <Button size="sm" variant="secondary" icon={Save} disabled={!report()?.ok || !dirty()} onClick={() => void save()}>{t("loops.design.save")}</Button>
                    <Button size="sm" variant="primary" icon={Play} disabled={!canStart()} title={dirty() ? t("loops.design.saveFirst") : !report()?.ok ? t("loops.design.fixFirst") : undefined} onClick={() => setDialog("start")}>{t("loops.design.start")}</Button>
                    <Show when={dirty()}><span class="loops-hint">{t("loops.design.unsaved")}</span></Show>
                  </div>
                  <Editor def={d()} onChange={edit} report={report()} pending={pending()} selected={selected()} onSelect={setSelected} />
                </>
              )}
            </Show>
          </div>
        </div>
      </Show>

      <Show when={view() === "runs"}>
        <div class="loops-runs">
          <nav class="loops-runlist" aria-label={t("loops.runs.title")}>
            <Show when={runRows().length} fallback={<p class="loops-hint">{t("loops.runs.empty")}</p>}>
              <ul role="list" class="loops-plain">
                <For each={runRows()}>
                  {(r) => (
                    <li>
                      <button type="button" class="loops-runbtn" aria-current={run() === r.runId ? "true" : undefined} onClick={() => setRun(r.runId)}>
                        <span class="loops-runbtn__name">{r.name}</span>
                        <span class="loops-runbtn__id">{r.repoId} · {r.runId}</span>
                        <Badge size="sm" tone={r.status.state === "done" ? "ok" : r.status.state === "failed" ? "danger" : r.status.state === "paused" ? "warn" : r.status.state === "cancelled" ? "neutral" : "accent"}>{t(`loops.status.${r.status.state}` as MessageKey)}</Badge>
                        <Show when={loopsInbox().some((i) => i.runId === r.runId)}><Badge size="sm" tone="warn">{t("loops.runs.needsYou")}</Badge></Show>
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </nav>
          <div class="loops-runs__main">
            <Show when={run()} keyed fallback={<EmptyState icon={ListChecks} title={t("loops.runs.none")} />}>{(id) => <RunView runId={id} onChanged={() => void refreshRuns()} />}</Show>
          </div>
        </div>
      </Show>

      <Show when={view() === "history"}>
        <History rows={runRows()} onOpen={(id) => (setRun(id), setView("runs"))} />
      </Show>

      <NewLoopDialog open={dialog() === "new"} onClose={() => setDialog(undefined)} onPick={pick} onImport={() => setDialog("import")} />
      <ImportDialog open={dialog() === "import"} onClose={() => setDialog(undefined)} onImported={async (d, save) => {
        const taken = (library()?.loops ?? []).map((l) => l.id);
        const next = { ...d, id: taken.includes(d.id) ? uniqueId(d.id, taken) : d.id };
        openDef(next, false);
        if (save) {
          try {
            await loopsApi().save(next, false);
            setSaved(next.id);
            setDirty(false);
            void refetch();
          } catch (e) {
            toast.error(t("loops.toast.saveFailed"), String((e as { message?: string }).message ?? e));
          }
        }
      }} />
      <StartDialog open={dialog() === "start"} def={def()} onClose={() => setDialog(undefined)} onStarted={(id) => (setDialog(undefined), setRun(id), setView("runs"), void refreshRuns())} />
    </div>
  );
}
