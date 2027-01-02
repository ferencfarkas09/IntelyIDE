import { createMemo, createSignal, createUniqueId, For, Show } from "solid-js";
import type { TurnFile, TurnWork } from "../../store/turnWork";
import { setSelectedFile } from "../../store/selection";
import { snapshots } from "../../store/snapshots";
import { resolveRepoPath } from "../../store/repoPath";
import { repoConfig } from "../../store/workspace";
import { ChevronRight, FileDiff, Icon, IconButton } from "../../ui-kit";
import { t } from "../../i18n";
import { fmtElapsed } from "./format";
import { splitPath } from "./Tools";

const sum = (files: readonly TurnFile[], of: "added" | "removed") => files.reduce((n, f) => n + f[of], 0);

function Delta(props: { added: number; removed: number }) {
  return (
    <span class="act-call__delta ui-tnum" role="img" aria-label={t("chat.tool.delta", { added: props.added, removed: props.removed })}>
      <span class="act-call__add" aria-hidden="true">+{props.added}</span>
      <span class="act-call__del" aria-hidden="true">−{props.removed}</span>
    </span>
  );
}

/** Where a path the tool reported is: the repository of the run that holds it and the path inside it. */
function placeInRepo(path: string, repoIds: readonly string[]) {
  const roots = repoIds.flatMap((id) => {
    const root = repoConfig(id)?.path;
    return root ? [{ id, path: root }] : [];
  });
  return resolveRepoPath(path, repoIds, roots, (id, rel) => !!snapshots()[id]?.changes.some((c) => c.path === rel));
}

function FileLine(props: { file: TurnFile; repoIds: readonly string[] }) {
  const at = createMemo(() => placeInRepo(props.file.path, props.repoIds));
  const parts = () => splitPath(at().path);
  /** The diff opens only while the file is still a change of its repository. */
  const changed = () => !!at().repoId && !!snapshots()[at().repoId!]?.changes.some((c) => c.path === at().path);
  return (
    <li class="turn-sum__file">
      <span class="act-call__target ui-mono" title={props.file.path}>
        <span class="act-call__dir">{parts()[0]}</span>
        <span class="act-call__base">{parts()[1]}</span>
      </span>
      <Delta added={props.file.added} removed={props.file.removed} />
      <Show when={changed()}>
        <IconButton icon={FileDiff} size="sm" label={t("inspector.files.openDiff", { name: parts()[1] })} tooltip={t("inspector.files.openTip")} onClick={() => setSelectedFile(at().repoId!, at().path)} />
      </Show>
    </li>
  );
}

/** The last line of a turn: how long it took, how many calls it made and what it changed; the files open under it. */
export function TurnSummary(props: { work: TurnWork; repoIds: readonly string[]; /** Why the turn stopped, when it did not simply end. */ stop?: string }) {
  const [open, setOpen] = createSignal(false);
  const listId = createUniqueId();
  const files = () => props.work.files;
  return (
    <div class="turn-sum" role="status" data-testid="turn-summary">
      <div class="turn-sum__line">
        <Show when={props.stop}>
          <span class="turn-sum__part turn-sum__stop">{props.stop}</span>
        </Show>
        <Show when={props.work.ms !== undefined}>
          <span class="turn-sum__part ui-tnum">{fmtElapsed(props.work.ms!)}</span>
        </Show>
        <Show when={props.work.calls > 0}>
          <span class="turn-sum__part ui-tnum">{t("chat.tool.calls", { n: props.work.calls })}</span>
        </Show>
        <Show when={files().length > 0}>
          <button type="button" class="turn-sum__files" aria-expanded={open()} aria-controls={open() ? listId : undefined} onClick={() => setOpen(!open())}>
            <span>{t("brief.files", { n: files().length })}</span>
            <Delta added={sum(files(), "added")} removed={sum(files(), "removed")} />
            <span class="act__chev" data-open={open() ? "" : undefined} aria-hidden="true">
              <Icon icon={ChevronRight} size={12} />
            </span>
          </button>
        </Show>
      </div>
      <Show when={open()}>
        <ul class="turn-sum__list" id={listId}>
          <For each={files()}>{(f) => <FileLine file={f} repoIds={props.repoIds} />}</For>
        </ul>
      </Show>
    </div>
  );
}
