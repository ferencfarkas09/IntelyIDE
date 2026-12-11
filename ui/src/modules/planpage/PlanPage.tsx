import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch, type JSX } from "solid-js";
import { PlanApprovalCard } from "../../components/chat/PlanApprovalCard";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import { call } from "../../ipc/rpc";
import type { TabInstance } from "../../platform/tabs";
import { agentRow, agentView, answerPermission } from "../../store/agents";
import type { PlanCardItem } from "../../store/agent-reducer";
import { Badge, Button, ChevronDown, ChevronRight, Dialog, Download, Icon, ListChecks, MessageSquare, TextArea, X } from "../../ui-kit";
import { buildRevision, MAX_COMMENTS, MAX_COMMENT_CHARS, type PlanComment } from "./comments";
import { renderDiagram, type DiagramFailure } from "./diagram";
import { downloadText, exportHtml, exportMarkdown } from "./export";
import { artifactFacts, showArtifactHint } from "./hint";
import { classifyLink, type LinkVerdict } from "./links";
import { plansOf, type PlanDoc } from "./planDocs";
import { linkTargets, renderPlanBlock } from "./render";
import { parsePlan, type Block, type Section, type StepItem } from "./sections";
import { stepStatuses, type StepStatus } from "./steps";
import "./planpage.css";

const reducedMotion = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
const [allComments, setAllComments] = createSignal<Record<string, PlanComment[]>>({});
let commentSeq = 0;

/** Markdown of one block: sanitised by `renderMarkdown`, then classes cut and links turned into buttons (render.ts). */
function Html(props: { raw: string }) {
  let host!: HTMLDivElement;
  createEffect(() => host.replaceChildren(renderPlanBlock(props.raw)));
  return <div class="md pp-md ui-selectable" ref={host} />;
}

function Diagram(props: { source: string }) {
  const result = createMemo(() => renderDiagram(props.source, { title: t("planpage.diagram.title") }));
  return (
    <Switch>
      <Match when={result()} keyed>
        {(r) =>
          r.ok ? (
            <figure class="pp-figure">
              <div class="pp-figure__canvas" tabindex="0" role="region" aria-label={t("planpage.diagram.title")} ref={(el) => el.replaceChildren(r.svg)} />
              <details class="pp-figure__text">
                <summary>{t("planpage.diagram.asText")}</summary>
                <ul>
                  <For each={r.edges}>{(e) => <li>{e}</li>}</For>
                </ul>
              </details>
            </figure>
          ) : (
            <div class="pp-diagram-fallback">
              <p class="pp-notice" role="note">
                {t("planpage.diagram.fallback", { why: t(`planpage.diagram.why.${(r as { reason: DiagramFailure }).reason}` as never) })}
              </p>
              <div class="md-codeblock" data-lang="mermaid">
                <pre class="md-code">
                  <code>{props.source}</code>
                </pre>
              </div>
            </div>
          )
        }
      </Match>
    </Switch>
  );
}

const STATUS_ICON: Record<StepStatus, string> = { todo: "○", doing: "◐", done: "●", skipped: "⊘", unknown: "" };

function Steps(props: { items: StepItem[]; status: Map<string, StepStatus> }) {
  return (
    <ul class="pp-steps" aria-label={t("planpage.steps.aria")}>
      <For each={props.items}>
        {(s) => {
          const st = () => props.status.get(s.key) ?? "unknown";
          return (
            <li class="pp-step" data-status={st()}>
              <span class="pp-step__mark" aria-hidden="true">
                {st() === "unknown" ? (s.checked ? "☑" : "☐") : STATUS_ICON[st()]}
              </span>
              <span class="pp-step__text">{s.text}</span>
              <span class="pp-step__status">{st() === "unknown" ? (s.checked ? t("planpage.step.checked") : t("planpage.step.unchecked")) : t(`planpage.step.${st()}` as never)}</span>
            </li>
          );
        }}
      </For>
    </ul>
  );
}

function Blocks(props: { blocks: Block[]; status: Map<string, StepStatus> }) {
  return (
    <For each={props.blocks}>
      {(b) => (
        <Switch>
          <Match when={b.kind === "md" && b}>{(x) => <Html raw={(x() as Extract<Block, { kind: "md" }>).raw} />}</Match>
          <Match when={b.kind === "diagram" && b}>{(x) => <Diagram source={(x() as Extract<Block, { kind: "diagram" }>).source} />}</Match>
          <Match when={b.kind === "steps" && b}>{(x) => <Steps items={(x() as Extract<Block, { kind: "steps" }>).items} status={props.status} />}</Match>
        </Switch>
      )}
    </For>
  );
}

const stateText = (d: PlanDoc): string => (d.state === "approved" && d.mode ? t("planpage.state.approvedIn", { mode: d.mode }) : t(`planpage.state.${d.state}` as never));
const stateTone = (s: PlanDoc["state"]) => (s === "approved" ? "ok" : s === "pending" ? "accent" : s === "revision" ? "warn" : "neutral");

/** Tab type `planpage`: the plan of one ExitPlanMode request as a page. Reads the run's transcript; sends nothing but the card's own answers. */
export default function PlanPage(props: { tab: TabInstance }) {
  const params = () => props.tab.params as { agentId: string; reqId: string };
  const [shownReq, setShownReq] = createSignal<string | undefined>(undefined);
  const found = createMemo(() => plansOf(params().agentId, agentView(params().agentId)?.items ?? []));
  const doc = createMemo(() => found().plans.find((p) => p.reqId === (shownReq() ?? params().reqId)));
  const parsed = createMemo(() => parsePlan(doc()?.text ?? ""));
  const todo = createMemo(() => {
    const items = agentView(params().agentId)?.items ?? [];
    for (let i = items.length - 1; i >= 0; i--) if (items[i].type === "plan") return (items[i] as PlanCardItem).items;
    return undefined;
  });
  const status = createMemo(() => stepStatuses(parsed().steps, todo(), (() => { const s = agentRow(params().agentId)?.status; return s === "done" || s === "error"; })()));
  const comments = () => allComments()[doc()?.id ?? ""] ?? [];
  const [closed, setClosed] = createSignal<ReadonlySet<string>>(new Set<string>());
  createEffect(() => {
    const secs = parsed().sections;
    // a very long plan opens its first sections only (a section is drawn when it is open)
    setClosed(secs.length > 40 ? new Set(secs.slice(20).map((s) => s.id)) : new Set<string>());
  });
  const toggle = (id: string) => setClosed((c) => { const n = new Set(c); if (!n.delete(id)) n.add(id); return n; });
  const [adding, setAdding] = createSignal<string | null>(null);
  const [draft, setDraft] = createSignal("");
  const [seed, setSeed] = createSignal<{ text: string; n: number } | undefined>(undefined);
  const [withComments, setWithComments] = createSignal(false);
  const [confirm, setConfirm] = createSignal<Extract<LinkVerdict, { kind: "confirm" }> | undefined>(undefined);
  const [blocked, setBlocked] = createSignal<string | undefined>(undefined);
  const timers = new Set<ReturnType<typeof setTimeout>>();
  onCleanup(() => timers.forEach(clearTimeout));
  let body!: HTMLElement;

  const addComment = (section: Section) => {
    const text = draft().trim().slice(0, MAX_COMMENT_CHARS);
    const d = doc();
    if (!text || !d || comments().length >= MAX_COMMENTS) return;
    setAllComments((m) => ({ ...m, [d.id]: [...(m[d.id] ?? []), { id: ++commentSeq, section: section.title, text }] }));
    setDraft("");
    setAdding(null);
  };
  const removeComment = (id: number) => {
    const d = doc();
    if (d) setAllComments((m) => ({ ...m, [d.id]: (m[d.id] ?? []).filter((c) => c.id !== id) }));
  };

  const onBodyClick = async (e: MouseEvent) => {
    const el = e.target instanceof Element ? e.target : null;
    const link = el?.closest<HTMLButtonElement>("button.pp-link");
    if (link) {
      const verdict = classifyLink(linkTargets.get(link) ?? "");
      setBlocked(undefined);
      if (verdict.kind === "inert") setBlocked(t("planpage.link.blocked", { why: t(`planpage.link.why.${verdict.reason}` as never) }));
      else if (verdict.kind === "loopback") void ipc.preview.openExternal(verdict.url).catch(() => undefined);
      else setConfirm(verdict);
      return;
    }
    const copy = el?.closest<HTMLButtonElement>("button.pp-copy");
    const code = copy?.parentElement?.querySelector("pre code");
    if (copy && code) {
      try {
        await navigator.clipboard.writeText(code.textContent ?? "");
        copy.dataset.copied = "";
        const timer = setTimeout(() => { timers.delete(timer); delete copy.dataset.copied; }, 1600);
        timers.add(timer);
      } catch {
        /* no clipboard in a locked-down webview: nothing to confirm */
      }
    }
  };
  // every fenced block of the page gets a copy button (the sanitised HTML cannot hold one)
  const addCopyButtons = () => {
    for (const block of body?.querySelectorAll<HTMLElement>(".md-codeblock") ?? []) {
      if (block.querySelector(":scope > .pp-copy")) continue;
      const b = document.createElement("button");
      b.type = "button";
      b.className = "pp-copy";
      b.setAttribute("aria-label", t("planpage.copyCode"));
      b.textContent = "⧉";
      block.appendChild(b);
    }
  };
  const observer = typeof MutationObserver === "function" ? new MutationObserver(addCopyButtons) : undefined;
  onCleanup(() => observer?.disconnect());

  const jump = (id: string) => {
    setClosed((c) => { const n = new Set(c); n.delete(id); return n; });
    const target = document.getElementById(`${props.tab.id}-${id}`);
    target?.scrollIntoView({ block: "start", behavior: reducedMotion() ? "auto" : "smooth" });
    target?.querySelector<HTMLElement>("button.pp-section__toggle")?.focus({ preventScroll: true });
  };
  const onOutlineKey = (e: KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const all = [...(e.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>("button")];
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    all[(at + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length]?.focus();
    e.preventDefault();
  };

  const exportAs = (kind: "md" | "html") => {
    const d = doc();
    if (!d) return;
    const c = withComments() ? comments() : [];
    if (kind === "md") downloadText("plan.md", "text/markdown", exportMarkdown(d.text, c));
    else downloadText("plan.html", "text/html", exportHtml(d.text, { title: parsed().title ?? t("planpage.fallbackTitle"), comments: c }));
  };
  const hint = () => showArtifactHint(artifactFacts(agentView(params().agentId)?.session?.effective.permission));

  return (
    <div class="pp">
      <Show when={doc()} fallback={<p class="pp-notice pp-empty">{t("planpage.missing")}</p>}>
        {(d) => (
          <>
            <header class="pp-head">
              <h1 class="pp-title">{parsed().title ?? t("planpage.fallbackTitle")}</h1>
              <div class="pp-meta">
                <Badge tone={stateTone(d().state)} size="sm">{stateText(d())}</Badge>
                <span>{t("planpage.run", { name: agentRow(d().agentId)?.title ?? d().agentId })}</span>
                <span>{new Date(d().createdAt).toLocaleString()}</span>
                <span>{t("planpage.size", { kib: Math.max(1, Math.round(new TextEncoder().encode(d().text).length / 1024)) })}</span>
                <Show when={found().plans.length > 1}>
                  <span class="pp-versions" role="group" aria-label={t("planpage.versions")}>
                    <For each={found().plans}>
                      {(p) => (
                        <button type="button" class="pp-version" aria-pressed={p.reqId === d().reqId} onClick={() => setShownReq(p.reqId)} title={stateText(p)}>
                          {t("planpage.version", { n: p.n })}
                        </button>
                      )}
                    </For>
                  </span>
                </Show>
                <Show when={found().older > 0}>
                  <span>{t("planpage.olderVersions", { n: found().older })}</span>
                </Show>
              </div>
              <Show when={d().truncated}>
                <p class="pp-notice">{t("planpage.truncated")}</p>
              </Show>
              <Show when={hint()}>
                <p class="pp-hint" role="note">{t("planpage.hint.artifact")}</p>
              </Show>
            </header>
            <div class="pp-layout">
              <nav class="pp-outline" aria-label={t("planpage.outlineAria")} onKeyDown={onOutlineKey}>
                <h2 class="pp-outline__title">{t("planpage.outline")}</h2>
                <button type="button" class="pp-skip" onClick={() => body.focus()}>{t("planpage.skip")}</button>
                <ul>
                  <For each={parsed().sections}>
                    {(s) => (
                      <li data-depth={s.depth}>
                        <button type="button" onClick={() => jump(s.id)}>{s.title}</button>
                      </li>
                    )}
                  </For>
                </ul>
              </nav>
              <main class="pp-body" tabindex="-1" ref={(el) => { body = el; observer?.observe(el, { childList: true, subtree: true }); }} onClick={(e) => void onBodyClick(e)}>
                <div class="pp-tools">
                  <Button size="sm" variant="ghost" onClick={() => setClosed(new Set<string>())}>{t("planpage.expandAll")}</Button>
                  <Button size="sm" variant="ghost" onClick={() => setClosed(new Set(parsed().sections.map((s) => s.id)))}>{t("planpage.collapseAll")}</Button>
                </div>
                <Show when={blocked()}>{(m) => <p class="pp-notice" role="status">{m()}</p>}</Show>
                <Blocks blocks={parsed().lead} status={status()} />
                <For each={parsed().sections}>
                  {(s) => {
                    const open = () => !closed().has(s.id);
                    const mine = () => comments().filter((c) => c.section === s.title);
                    const Heading = (hp: { children: JSX.Element }) => (s.depth === 2 ? <h2 class="pp-section__h">{hp.children}</h2> : <h3 class="pp-section__h">{hp.children}</h3>);
                    return (
                      <section class="pp-section" data-depth={s.depth} id={`${props.tab.id}-${s.id}`}>
                        <Heading>
                          <button type="button" class="pp-section__toggle" aria-expanded={open()} aria-controls={`${props.tab.id}-${s.id}-body`} onClick={() => toggle(s.id)}>
                            <Icon icon={open() ? ChevronDown : ChevronRight} size={14} />
                            <span>{s.title}</span>
                          </button>
                        </Heading>
                        <div class="pp-section__body" id={`${props.tab.id}-${s.id}-body`} hidden={!open()}>
                          <Show when={open()}>
                            <Blocks blocks={s.blocks} status={status()} />
                            <ul class="pp-comments">
                              <For each={mine()}>
                                {(c) => (
                                  <li class="pp-comment">
                                    <Icon icon={MessageSquare} size={12} />
                                    <span>{c.text}</span>
                                    <button type="button" class="pp-comment__x" aria-label={t("planpage.commentRemove")} onClick={() => removeComment(c.id)}><Icon icon={X} size={12} /></button>
                                  </li>
                                )}
                              </For>
                            </ul>
                            <Show
                              when={adding() === s.id}
                              fallback={
                                <Show when={d().state === "pending" && comments().length < MAX_COMMENTS}>
                                  <Button size="sm" variant="ghost" icon={MessageSquare} aria-label={t("planpage.commentFor", { title: s.title })} onClick={() => { setDraft(""); setAdding(s.id); }}>{t("planpage.comment")}</Button>
                                </Show>
                              }
                            >
                              <div class="pp-commentform">
                                <TextArea ref={(el: HTMLTextAreaElement) => queueMicrotask(() => el.focus({ preventScroll: true }))} minRows={2} maxRows={6} maxLength={MAX_COMMENT_CHARS} aria-label={t("planpage.commentFor", { title: s.title })} placeholder={t("planpage.commentPlaceholder")} value={draft()} onInput={(e) => setDraft(e.currentTarget.value)} />
                                <div class="pp-commentform__row">
                                  <Button size="sm" variant="secondary" disabled={!draft().trim()} onClick={() => addComment(s)}>{t("planpage.commentAdd")}</Button>
                                  <Button size="sm" variant="ghost" onClick={() => setAdding(null)}>{t("planpage.commentCancel")}</Button>
                                </div>
                              </div>
                            </Show>
                          </Show>
                        </div>
                      </section>
                    );
                  }}
                </For>
                <Show when={parsed().more}>
                  <p class="pp-notice">{t("planpage.moreSections")}</p>
                </Show>
              </main>
            </div>
            <footer class="pp-foot">
              <div class="pp-foot__row">
                <Button size="sm" variant="secondary" icon={Download} onClick={() => exportAs("md")}>{t("planpage.exportMd")}</Button>
                <Button size="sm" variant="secondary" icon={Download} onClick={() => exportAs("html")}>{t("planpage.exportHtml")}</Button>
                <Button size="sm" variant="ghost" onClick={() => { setClosed(new Set<string>()); requestAnimationFrame(() => window.print()); }}>{t("planpage.print")}</Button>
                <Show when={comments().length > 0}>
                  <label class="pp-check">
                    <input type="checkbox" checked={withComments()} onChange={(e) => setWithComments(e.currentTarget.checked)} />
                    <span>{t("planpage.exportComments")}</span>
                  </label>
                </Show>
                <span class="pp-foot__note">{t("planpage.exportNote")}</span>
              </div>
              <Show when={d().state === "pending" && comments().length > 0}>
                <div class="pp-foot__row">
                  <Icon icon={ListChecks} size={14} />
                  <span>{t("planpage.comments", { n: comments().length })}</span>
                  <Button size="sm" variant="secondary" onClick={() => setSeed({ text: buildRevision(comments()), n: (seed()?.n ?? 0) + 1 })}>{t("planpage.useComments")}</Button>
                  <span class="pp-foot__note">{t("planpage.useCommentsDesc")}</span>
                </div>
              </Show>
              <Show when={d().state === "pending"}>
                <PlanApprovalCard compact item={d().item} agentId={d().agentId} seedNote={seed()} mcp={agentRow(d().agentId)?.mcp} onAnswer={(decision, extra) => void answerPermission(d().agentId, d().reqId, decision, extra).catch(() => undefined)} />
              </Show>
            </footer>
            <Dialog open={!!confirm()} onClose={() => setConfirm(undefined)} title={t("planpage.link.title")} description={t("planpage.link.body")} size="md" role="alertdialog"
              footer={
                <>
                  <Button variant="secondary" data-autofocus onClick={() => setConfirm(undefined)}>{t("planpage.link.cancel")}</Button>
                  <Button variant="primary" onClick={() => { const c = confirm(); setConfirm(undefined); if (c) void call("open_external", { url: c.url }).catch(() => undefined); }}>{t("planpage.link.open")}</Button>
                </>
              }
            >
              <p class="pp-url" data-testid="plan-link-url">{confirm()?.url}</p>
            </Dialog>
          </>
        )}
      </Show>
    </div>
  );
}
