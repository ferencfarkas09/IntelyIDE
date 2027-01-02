import { createVirtualizer } from "@tanstack/solid-virtual";
import { createEffect, createMemo, createSignal, For, Match, on, onCleanup, Show, Switch, untrack } from "solid-js";
import { buildRows, currentStep, isExitPlan, pendingPermissions, pendingQuestions, placePlans, type AgentView, type NoteItem, type PermissionItem, type TranscriptItem, type TranscriptRow } from "../../store/agent-reducer";
import { groupRows, type DisplayRow } from "../../store/toolGroups";
import { toolActivity } from "../../store/toolActivity";
import { turnSoFar, turnWork } from "../../store/turnWork";
import { ActivityGroup, type OpenState } from "./Activity";
import { agentRow, agentView, answerPermission, answerQuestion, sendMessage, sendNote } from "../../store/agents";
import { ArrowDown, EmptyState, IconButton, MessageSquare, ScrollArea } from "../../ui-kit";
import { keepsFollowing, scrollMove } from "../../ui-kit/follow";
import { CONTINUE_TEXT, ErrorCard, PermissionCard, PlanCard, QuestionCard, REVEAL_EVENT, ThinkingBlock, TurnMarker } from "./Cards";
import { PlanApprovalCard } from "./PlanApprovalCard";
import { fmtElapsed } from "./format";
import { estimateRow } from "./rowSize";
import { Markdown } from "./Markdown";
import { TranscriptRun } from "./PluginRefusal";
import { ToolCard } from "./Tools";
import { NoteRow, noteFailure } from "./Notes";
import { AgentAvatar, CopyButton, MessageMeta, clock } from "./Bubbles";
import { SharedPermission, SharedQuestion } from "./ReadOnlyCards";
import { MessageAttachments } from "../../modules/attachments/Chips";
import { t } from "../../i18n";

const STICK_PX = 64;
/** A request card is never taller than the visible transcript minus this (the row's own padding and a little air). */
const CARD_MARGIN_PX = 16;
/** ... and never shorter than this, however small the pane is. */
const CARD_MIN_PX = 96;

/** Which side of the conversation a row is on: the person's bubbles on the right, everything the agent does on the left, markers between. */
type Side = "user" | "agent" | "aside";
const sideOf = (item: TranscriptItem | undefined): Side => (item?.type === "user" ? "user" : !item || item.type === "note" || item.type === "turn" ? "aside" : "agent");

/** Who the agent side speaks as: the run's provider and role (a teammate's shared run has neither, and gets a neutral mark). */
interface Speaker {
  provider?: string;
  role?: string;
}

function RowView(props: { agentId: string; row: DisplayRow; prev?: DisplayRow; open: OpenState; live: boolean; /** The run is at work. */ working: boolean; speaker: Speaker; lastErrorKey: string | undefined; lastTurnKey: string | undefined; canRetry: boolean; retryText: string | undefined; readOnly?: boolean; who?: string; items: () => readonly TranscriptItem[] }) {
  // A note can be added while the run works and its provider takes notes (the capability of the session beats the static one of the run).
  const canNote = () => {
    const view = agentView(props.agentId);
    if (props.readOnly) return false;
    return !!view?.turnActive && (view.caps ?? agentRow(props.agentId)?.caps)?.notes === true;
  };
  // The turn ended before the agent made another tool call: the latest such note can still go out as a message of its own (an older one
  // would be stale, and a run that works again has its own notes).
  const canResend = (n: NoteItem) => {
    const view = agentView(props.agentId);
    if (props.readOnly || !view || view.turnActive || n.state !== "dropped" || n.reason !== "turnEnded") return false;
    const last = [...view.items].reverse().find((i) => i.type === "note" || i.type === "user");
    return last === n || (last?.type === "note" && last.key === n.key);
  };
  const noteTo = (parentToolId: string | undefined) => (text: string) =>
    sendNote(props.agentId, text, parentToolId).catch((e) => {
      noteFailure(e);
      throw e;
    });
  const of = <K extends TranscriptItem["type"]>(type: K) => {
    const item = props.row.item;
    return item.type === type ? (item as Extract<TranscriptItem, { type: K }>) : undefined;
  };
  const permission = (p: PermissionItem) => (
    // The card shows a refused answer itself (it goes back to pending with the reason), so the rejection needs no second report here.
    <Show
      when={isExitPlan(p.intent)}
      fallback={<PermissionCard item={p} delegates={agentView(props.agentId)?.delegates} runTitle={(id) => agentRow(id)?.title} onAnswer={(d, extra) => void answerPermission(props.agentId, p.reqId, d, extra).catch(() => {})} />}
    >
      <PlanApprovalCard item={p} agentId={props.agentId} mcp={agentRow(props.agentId)?.mcp} onAnswer={(d, extra) => void answerPermission(props.agentId, p.reqId, d, extra).catch(() => {})} />
    </Show>
  );
  /** What a turn came to. A turn that ended does not change any more, so it is worked out once, not on every event of the next one. */
  const work = createMemo(() => {
    const end = of("turn");
    return end ? untrack(() => turnWork(props.items(), end.key)) : undefined;
  });
  /** A member of an activity group that is not a call or a thought: a settled request, drawn as its resolved line. */
  const member = (row: TranscriptRow) => (row.item.type === "permission" ? (props.readOnly ? <SharedPermission item={row.item} /> : permission(row.item)) : null);
  /** The first row of a run of agent rows carries the avatar, the name and the time. */
  const lead = () => sideOf(props.prev?.item) !== "agent";
  const body = () => (
    <Switch>
      <Match when={props.row.group}>{(g) => <ActivityGroup group={g()} state={props.open} live={props.live} member={member} shared={props.readOnly} />}</Match>
      <Match when={of("user")}>
        {(u) => (
          <div class="msg msg--user" data-self={props.who ? undefined : ""}>
            <div class="msg__meta" data-align="end">
              <span class="msg__who msg__name">{props.who ?? t("chat.you")}</span>
              <Show when={clock(u().ts)}>
                <time class="msg__time ui-tnum">{clock(u().ts)}</time>
              </Show>
            </div>
            <div class="msg__bubble">
              <Show when={u().text}>
                <div class="msg__text ui-selectable">{u().text}</div>
              </Show>
              <Show when={u().attachments?.length}>
                <MessageAttachments items={u().attachments!} />
              </Show>
              <Show when={u().text}>
                <CopyButton text={() => u().text} />
              </Show>
            </div>
          </div>
        )}
      </Match>
      <Match when={of("text")}>
        {(m) => (
          <div class="msg msg--agent" data-streaming={m().done ? undefined : ""}>
            <div class="msg__bubble">
              <Markdown text={m().text} />
              <Show when={m().done && m().text.trim() !== ""}>
                <CopyButton text={() => m().text} />
              </Show>
            </div>
          </div>
        )}
      </Match>
      <Match when={of("thinking")}>{(th) => <ThinkingBlock item={th()} />}</Match>
      <Match when={of("tool")}>
        {(tool) => (
          <ToolCard
            item={tool()}
            children={props.row.children}
            notes={props.row.notes}
            delegates={agentView(props.agentId)?.delegates}
            onNote={canNote() ? noteTo(tool().toolId) : undefined}
            onNoteToLead={canNote() ? (text) => void noteTo(undefined)(text).catch(() => {}) : undefined}
          />
        )}
      </Match>
      <Match when={of("note")}>{(n) => <NoteRow item={n()} onSendAsMessage={canResend(n()) ? (text) => void sendMessage(props.agentId, text).catch(() => {}) : undefined} />}</Match>
      <Match when={props.readOnly ? of("permission") : undefined}>{(p) => <SharedPermission item={p()} />}</Match>
      <Match when={props.readOnly ? of("question") : undefined}>{(q) => <SharedQuestion item={q()} />}</Match>
      <Match when={of("permission")}>{(p) => permission(p())}</Match>
      <Match when={of("question")}>{(q) => <QuestionCard item={q()} onAnswer={(a) => void answerQuestion(props.agentId, q().reqId, a)} />}</Match>
      <Match when={of("plan")}>{(p) => <PlanCard item={p()} live={props.working} state={props.open} />}</Match>
      <Match when={of("error")}>
        {(e) => <ErrorCard item={e()} canRetry={props.canRetry && props.lastErrorKey === e().key && props.retryText !== undefined} onRetry={() => void sendMessage(props.agentId, props.retryText!)} />}
      </Match>
      <Match when={of("turn")}>{(turn) => <TurnMarker item={turn()} canContinue={props.canRetry && props.lastTurnKey === turn().key} onContinue={() => void sendMessage(props.agentId, CONTINUE_TEXT).catch(() => {})} work={work()} repoIds={untrack(() => agentRow(props.agentId)?.repoIds)} />}</Match>
    </Switch>
  );
  return (
    <Show when={sideOf(props.row.item) === "agent"} fallback={body()}>
      <div class="msg-row" data-lead={lead() ? "" : undefined}>
        <div class="msg-row__avatar">
          <Show when={lead()}>
            <AgentAvatar provider={props.speaker.provider} role={props.speaker.role} />
          </Show>
        </div>
        <div class="msg-row__main">
          <Show when={lead()}>
            <MessageMeta name={props.speaker.role === "auto" ? t("runs.role.auto") : props.speaker.role} time={props.row.item.ts} />
          </Show>
          {body()}
        </div>
      </div>
    </Show>
  );
}

/**
 * Virtualised transcript. Follows the stream while you are at the bottom; scrolling up pauses that until "Jump to latest".
 * `readOnly` is a teammate's shared run (Team): no notes, no retry or continue, and permission cards and questions are shown as
 * information only. `who` names the author of the prompts.
 */
export function Transcript(props: { agentId: string; view: AgentView; readOnly?: boolean; who?: string }) {
  // A turn that ended in an error is already said by the error banner right above its marker.
  const baseRows = createMemo(() => {
    const all = buildRows(props.view.items);
    return placePlans(all.filter((r, i) => !(r.item.type === "turn" && r.item.stopReason === "error" && all[i - 1]?.item.type === "error")));
  });
  // Compact tool activity (the default): the calls between two messages fold into one row; the calls a waiting request asks about
  // mark their group as waiting. Detailed: one card per call, as before.
  const rows = createMemo<DisplayRow[]>(() => {
    if (toolActivity() === "detailed") return baseRows();
    const waiting = new Set(pendingPermissions(props.view).map((p) => p.toolId));
    return groupRows(baseRows(), waiting);
  });
  // Which groups and calls the person opened or closed (keyed per run: the keys of two runs can be the same). Held here, not in
  // the row, so a choice survives the virtualiser dropping the row while it is off screen.
  const [manualOpen, setManualOpen] = createSignal<Record<string, boolean>>({});
  const openState: OpenState = {
    isOpen: (key) => manualOpen()[`${props.agentId}|${key}`],
    toggle: (key, open, anchor) => {
      keepInPlace(anchor);
      setManualOpen((m) => ({ ...m, [`${props.agentId}|${key}`]: open }));
    },
  };
  const [scrollEl, setScrollEl] = createSignal<HTMLDivElement>();
  const [stick, setStick] = createSignal(true);
  // A request card was scrolled into view by its own code (`revealRequest`) and that is not the end of the list: the end is not
  // pinned over it, and no "jump to latest" is offered, until the request is answered or the person scrolls.
  const [held, setHeld] = createSignal(false);

  const virt = createVirtualizer({
    get count() {
      return rows().length;
    },
    getScrollElement: () => scrollEl() ?? null,
    estimateSize: (i) => estimateRow(rows()[i]),
    getItemKey: (i) => rows()[i]?.key ?? i,
    overscan: 8,
  });
  // The virtualiser's own rule decides when a row that changes size moves the view (a re-measured row only when it is wholly above
  // the fold, so a long reply that streams while you read further up does not drag the view). Only while a toggled group or call
  // is held in place (`keepInPlace`, two frames) is a predicate set: that row never moves the view, the others only when they are
  // wholly above the fold.
  let anchorIndex: number | undefined;
  const anchorRule = (item: { index: number; end: number }, _delta: number, instance: { scrollOffset: number | null }) => item.index !== anchorIndex && item.end <= (instance.scrollOffset ?? 0);

  // WebKit holds back resize notifications while the window is hidden or covered (a locked screen, another Space): rows that changed
  // height meanwhile keep their old measure and the next row is drawn over them. Measure the rows on screen again when it comes back.
  // (virt.measureElement(el) is no use here: without a ResizeObserver entry it hands back the size it already has, so the DOM is read
  // and handed to resizeItem directly. A box with no height is a hidden pane: its rows keep their sizes until it is shown again.)
  const remeasure = () => {
    for (const el of scrollEl()?.querySelectorAll<HTMLElement>(".transcript__row") ?? []) {
      const height = Math.round(el.getBoundingClientRect().height);
      if (height > 0) virt.resizeItem(Number(el.dataset.index), height);
    }
  };
  const onVisible = () => {
    if (!document.hidden) remeasure();
  };
  document.addEventListener("visibilitychange", onVisible);
  window.addEventListener("focus", remeasure);
  onCleanup(() => {
    document.removeEventListener("visibilitychange", onVisible);
    window.removeEventListener("focus", remeasure);
    cancelAnimationFrame(measureFrame);
    cancelAnimationFrame(anchorFrame);
  });

  let pinFrame = 0;
  let anchorFrame = 0;
  // True while a group or call that was just toggled is held where it is on screen: no pin to the end moves it meanwhile.
  let anchoring = false;
  let measureFrame = 0;
  // True from a sign of user intent (wheel up, keys, drag) until `release` has looked at where the scroll ended up.
  // Every pin checks it when it RUNS, not when it was queued: whichever frame callback comes first, a pin queued by the
  // stream can never undo a scroll the user has just started.
  let releasing = false;
  const mayPin = () => stick() && !releasing && !anchoring;
  const toBottom = () => {
    cancelAnimationFrame(pinFrame);
    pinFrame = requestAnimationFrame(() => {
      const el = scrollEl();
      if (el && mayPin()) el.scrollTop = el.scrollHeight;
    });
  };
  const gap = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight;
  /**
   * The person opened or closed a group (or a call in it): the toggle they pressed stays where it is on screen while the row
   * grows or shrinks and is measured again (two frames), whatever the stream or the end of the list does meanwhile. Then the list
   * follows the end again only if the end is in view.
   */
  const keepInPlace = (anchor: HTMLElement) => {
    const el = scrollEl();
    if (!el) return;
    const row = anchor.closest<HTMLElement>(".transcript__row");
    anchorIndex = row ? Number(row.dataset.index) : undefined;
    const y0 = anchor.getBoundingClientRect().top;
    anchoring = true;
    virt.shouldAdjustScrollPositionOnItemSizeChange = anchorRule;
    cancelAnimationFrame(pinFrame);
    cancelAnimationFrame(anchorFrame);
    anchorFrame = requestAnimationFrame(() => {
      anchorFrame = requestAnimationFrame(() => {
        if (anchor.isConnected) {
          const dy = anchor.getBoundingClientRect().top - y0;
          if (Math.abs(dy) >= 1) el.scrollTop += dy;
        }
        anchoring = false;
        anchorIndex = undefined;
        virt.shouldAdjustScrollPositionOnItemSizeChange = undefined;
        lastTop = el.scrollTop;
        if (!held()) setStick(gap(el) <= STICK_PX);
      });
    });
  };
  // The DOM of a row is keyed by the row's key, not by the virtual item object (which is recreated on every measurement),
  // so expanded cards and typed answers survive streaming and scrolling.
  const rowIndex = createMemo(() => new Map(rows().map((r, i) => [r.key, i])));
  const visibleKeys = createMemo(() => virt.getVirtualItems().map((v) => rows()[v.index]?.key).filter((k): k is string => k !== undefined));
  const startOf = (index: number) => virt.getVirtualItems().find((v) => v.index === index)?.start ?? 0;

  createEffect(
    on([() => props.view.lastSeq, () => virt.getTotalSize()], () => {
      if (stick()) toBottom();
    }),
  );
  // Rows grow after they are measured, which also moves scrollTop away from the bottom; that is layout, not the user.
  // So a scroll event can only turn following ON; turning it off needs a sign of intent (wheel up, touch, scrollbar drag, keys).
  // Close to the bottom counts as the bottom only for a scroll that is not going up (see `keepsFollowing`).
  let lastTop = 0;
  const onScroll = () => {
    const el = scrollEl();
    if (!el) return;
    const move = scrollMove(lastTop, el.scrollTop);
    lastTop = el.scrollTop;
    // held on a request: only the person (wheel, touch, drag, keys: see `watch`) or the answer lets go
    if (held()) return;
    if (keepsFollowing(gap(el), move, STICK_PX)) setStick(true);
    else if (dragging) setStick(false);
  };
  let dragging = false;
  // The wheel event fires before the scroll position changes, so the decision waits one frame; `releasing` holds every pin until then.
  let releaseFrame = 0;
  // `up`: the sign of intent says "up" (wheel up, PageUp, Home, ArrowUp); a touch or a drag says it by where the scroll ended up.
  const release = (up = false) => {
    setHeld(false);
    releasing = true;
    cancelAnimationFrame(pinFrame);
    cancelAnimationFrame(releaseFrame);
    const from = scrollEl()?.scrollTop ?? 0;
    releaseFrame = requestAnimationFrame(() => {
      releasing = false;
      const el = scrollEl();
      if (el) setStick(keepsFollowing(gap(el), up ? "up" : scrollMove(from, el.scrollTop), STICK_PX));
    });
  };
  const watch = (el: HTMLDivElement) => {
    // Any scroll the person starts ends the hold on a request (the keys of the card itself are not such a sign).
    const letGo = () => held() && setHeld(false);
    el.addEventListener("wheel", letGo, { passive: true });
    el.addEventListener("touchmove", letGo, { passive: true });
    el.addEventListener("keydown", (e) => ["PageUp", "PageDown", "Home", "End", "ArrowUp", "ArrowDown"].includes(e.key) && !(e.target instanceof Element && e.target.closest("section.perm")) && letGo());
    el.addEventListener("wheel", (e) => e.deltaY < 0 && release(true), { passive: true });
    el.addEventListener("touchmove", () => release(), { passive: true });
    el.addEventListener("pointerdown", (e) => {
      if (e.target !== el) return;
      dragging = true;
      addEventListener("pointerup", () => ((dragging = false), release()), { once: true });
    });
    el.addEventListener("keydown", (e) => ["PageUp", "Home", "ArrowUp"].includes(e.key) && release(true));
    new ResizeObserver(() => mayPin() && (el.scrollTop = el.scrollHeight)).observe(el.firstElementChild ?? el);
    // A request card that was brought into view: where it is now is where the list stays (a card is at most as tall as the
    // viewport, so pinning the end could only hide the top of an earlier request).
    el.addEventListener(REVEAL_EVENT, () => {
      if (gap(el) <= 1) {
        // the request is the end of the list: following it is the same thing
        if (held()) (setHeld(false), setStick(true));
        return;
      }
      cancelAnimationFrame(pinFrame);
      lastTop = el.scrollTop;
      setHeld(true);
      setStick(false);
    });
    // The height a request card may take: the visible height of this scroller, so its title and its buttons are on screen together.
    const cardRoom = () => el.clientHeight > 0 && el.style.setProperty("--perm-max", `${Math.max(el.clientHeight - CARD_MARGIN_PX, CARD_MIN_PX)}px`);
    cardRoom();
    // The pane itself coming back from a zero size (a hidden layout, a collapsed split) or changing width: the rows were measured
    // against the old box (or against nothing), so measure the ones on screen again instead of waiting for a layout switch.
    let seenW = el.clientWidth;
    let seenH = el.clientHeight;
    new ResizeObserver(() => {
      const revived = (seenW === 0 || seenH === 0) && el.clientWidth > 0 && el.clientHeight > 0;
      const resized = el.clientWidth !== seenW;
      seenW = el.clientWidth;
      seenH = el.clientHeight;
      cardRoom();
      // a frame later: the virtual list first has to draw the rows the new box shows
      if (revived || resized) {
        cancelAnimationFrame(measureFrame);
        measureFrame = requestAnimationFrame(remeasure);
      }
    }).observe(el);
    setScrollEl(el);
  };
  const needsYou = () => !props.readOnly && pendingPermissions(props.view).length + pendingQuestions(props.view).length > 0;
  // The last request was answered: the list that was held on a request follows the stream again.
  createEffect(
    on(needsYou, (waiting) => {
      if (waiting || !held()) return;
      setHeld(false);
      setStick(true);
      toBottom();
    }),
  );

  const lastError = createMemo(() => [...props.view.items].reverse().find((i) => i.type === "error")?.key);
  const retryText = createMemo(() => {
    const u = [...props.view.items].reverse().find((i) => i.type === "user");
    return u?.type === "user" ? u.text : undefined;
  });
  // (the task list stands under the newest row while the run works: what the agent does last is the row above it)
  const newest = createMemo(() => {
    const all = rows();
    let i = all.length - 1;
    while (i >= 0 && all[i]!.item.type === "plan") i--;
    return all[i];
  });
  const lastRowKey = createMemo(() => newest()?.key);
  const idle = () => !props.view.turnActive;
  // (a memo: rows ask for it while they render, and looking a run up merges the live view of every run)
  const speaker = createMemo<Speaker>(
    () => {
      const row = agentRow(props.agentId);
      return { provider: row?.provider, role: row?.role };
    },
    { provider: undefined, role: undefined },
    { equals: (a, b) => a.provider === b.provider && a.role === b.role },
  );
  // Below the list: the agent is at work and nothing is streaming into a message right now (a streaming message has its own caret).
  const last = () => newest()?.item;
  const streaming = () => {
    const item = last();
    return item?.type === "text" && !item.done;
  };
  // The newest row is a group at work: its own live line says what happens, so no second "Working" line under it.
  const liveGroup = () => {
    const row = newest();
    return !!row?.group && row.group.state === "running";
  };
  // The turn at work: its time so far and its calls. With a real clock the line stays for the whole turn, so nothing jumps when the
  // agent goes from a call to a message; without one (a replayed log) it is there only while nothing else shows the work.
  const soFar = createMemo(() => (props.view.turnActive ? turnSoFar(props.view.items) : { calls: 0 }), { calls: 0 }, { equals: (a, b) => a.since === b.since && a.calls === b.calls });
  const [now, setNow] = createSignal(Date.now());
  createEffect(() => {
    if (soFar().since === undefined) return;
    setNow(Date.now());
    const tick = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(tick));
  });
  // (a throttled turn says so in the banner above the composer: a second line under the list would only take its room)
  const working = () => props.view.turnActive && rows().length > 0 && !props.view.throttle && (needsYou() || soFar().since !== undefined || (!streaming() && !liveGroup()));
  const workingText = () => (needsYou() ? t("runs.activity.waiting") : (currentStep(props.view.items)?.active ?? (props.view.state === "thinking" ? t("runs.activity.thinking") : t("runs.activity.working"))));

  return (
    <div class="transcript" data-testid="transcript" data-activity={toolActivity()}>
      <Show when={rows().length > 0} fallback={<EmptyState icon={MessageSquare} size="sm" title={t("chat.waiting")} description={t("chat.waitingDesc")} />}>
        <ScrollArea class="transcript__scroll" ref={(el) => queueMicrotask(() => watch(el))} onScroll={onScroll} role="log" aria-live="off" aria-label={t("chat.transcript")}>
          <div class="transcript__inner" style={{ height: `${virt.getTotalSize()}px` }}>
            <For each={visibleKeys()}>
              {(key) => {
                const index = () => rowIndex().get(key) ?? 0;
                return (
                  <Show when={rows()[index()]}>
                    {(row) => (
                      <div class="transcript__row" data-index={index()} ref={(el) => queueMicrotask(() => virt.measureElement(el))} style={{ transform: `translateY(${startOf(index())}px)` }}>
                        <div class="transcript__col">
                          <TranscriptRun.Provider value={() => (props.readOnly ? undefined : props.agentId)}>
                            <RowView agentId={props.agentId} row={row()} prev={rows()[index() - 1]} open={openState} live={props.view.turnActive && row().key === lastRowKey()} working={props.view.turnActive} speaker={speaker()} lastErrorKey={lastError()} lastTurnKey={lastRowKey()} canRetry={idle() && !props.readOnly} retryText={retryText()} readOnly={props.readOnly} who={props.who} items={() => props.view.items} />
                          </TranscriptRun.Provider>
                        </div>
                      </div>
                    )}
                  </Show>
                );
              }}
            </For>
          </div>
        </ScrollArea>
      </Show>
      <Show when={working()}>
        <div class="transcript__typing" aria-hidden="true" data-waiting={needsYou() ? "" : undefined}>
          <div class="transcript__col">
            <span class="typing">
              <Show when={!needsYou()}>
                <span class="typing__dots">
                  <i />
                  <i />
                  <i />
                </span>
              </Show>
              <span class="typing__text">{workingText()}</span>
              <Show when={soFar().since}>{(since) => <span class="typing__meta ui-tnum">{fmtElapsed(now() - since())}</span>}</Show>
              <Show when={soFar().since !== undefined && soFar().calls > 0}>
                <span class="typing__meta ui-tnum">{t("chat.tool.calls", { n: soFar().calls })}</span>
              </Show>
            </span>
          </div>
        </div>
      </Show>
      <Show when={!stick() && !held() && rows().length > 0}>
        <div class="transcript__jump" data-tone={needsYou() ? "warn" : undefined}>
          <IconButton
            icon={ArrowDown}
            label={needsYou() ? t("chat.jumpRequest") : t("chat.jumpLatest")}
            variant="secondary"
            onClick={() => {
              releasing = false;
              setStick(true);
              toBottom();
            }}
          />
        </div>
      </Show>
    </div>
  );
}
