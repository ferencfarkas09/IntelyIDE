import { createSignal, For, lazy, Match, onCleanup, Show, Suspense, Switch, useContext } from "solid-js";
import { agentRow } from "../../store/agents";
import type { ConfirmOffer, LikePattern } from "../../store/agent-types";
import type { ErrorItem, PermissionItem, PlanCardItem, QuestionItem, ThinkingItem, TurnItem } from "../../store/agent-reducer";
import { thoughtSeconds } from "../../store/toolGroups";
import type { DelegateInfo, PermissionDecision, QuestionAnswer, SessionAllowKind, SessionAllowOffer, StopReason } from "../../store/agent-types";
import { Badge, Ban, Brain, Button, Check, ChevronRight, CircleAlert, CircleDashed, CircleEllipsis, CircleQuestionMark, Icon, Input, ListChecks, ShieldAlert, ShieldCheck, Spinner, TriangleAlert } from "../../ui-kit";
import { t, type MessageKey } from "../../i18n";
import type { OpenState } from "./Activity";
import { errorWording, intentActor, RISK } from "./format";
import { TranscriptRun } from "./PluginRefusal";
import { isRoleRule, refusalHeadline } from "./refusal";
import { MODE_META, modeErrorText } from "./modes";
import "./modes.css";
import type { TurnWork } from "../../store/turnWork";
import { TurnSummary } from "./TurnSummary";

/** In the order of the buttons: Deny comes first, so the choice that changes nothing is the nearest one; Allow once is the filled button. */
const DECISIONS: { id: PermissionDecision; label: MessageKey; variant: "primary" | "secondary"; title: MessageKey }[] = [
  { id: "deny", label: "chat.decision.deny", variant: "secondary", title: "chat.decision.denyTip" },
  { id: "allowOnce", label: "chat.decision.allowOnce", variant: "primary", title: "chat.decision.allowOnceTip" },
  // The session allow: what exactly it allows is the sentence above the buttons (`scopeSentence`), which is also this button's tooltip.
  { id: "allowRun", label: "modes.allowSession", variant: "secondary", title: "modes.allowSession" },
  // "Allow everything for this session": a second click on a warning first (the host refuses it without that confirmation)
  { id: "allowEverything", label: "modes.allowEverything", variant: "secondary", title: "modes.allowEverythingTip" },
];

const focused = new Set<string>();
const isTextField = (el: Element | null): el is HTMLInputElement | HTMLTextAreaElement => el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement;

/* ---- Typing guard -------------------------------------------------------------------------------------------------------------
 * A person in the composer must never lose the focus to a card, empty field or not: the next space or Enter would answer a
 * request. Looking at `document.activeElement` when the card arrives is not enough, because the composer can lose the focus
 * without the person doing anything: a `<Suspense>` above the run view that falls back for a moment takes its content out of the
 * document and puts it back, and a field that leaves the document is blurred. So the composer reports its focus here, and a blur
 * nobody asked for is undone, caret included.
 * A second guard does not depend on the focus at all: Enter, Space or a printable key that lands on a card's control within
 * `TYPING_GUARD_MS` of the last key typed in the composer was meant for the composer. It is put there (the character inserted
 * at the caret) and the control is not activated. Pointer clicks are never touched. */
let typing: { field: HTMLTextAreaElement; start: number; end: number; lost: boolean } | undefined;
let lastPointerDown = 0;
let pointerWatched = false;
const RESTORE_MS = [0, 16, 50, 120, 250, 500];
/** For this long after a key typed in the composer, keys that land on a card go back to the composer. */
export const TYPING_GUARD_MS = 1500;
let lastComposerKey: { field: HTMLTextAreaElement; at: number } | undefined;

/** True while the composer holds the focus (or just lost it without the person's doing), or another text field with text in it does. */
export function personIsTyping(): boolean {
  if (typing) return true;
  const active = document.activeElement;
  if (active instanceof HTMLElement && active.closest(".composer")) return true;
  return isTextField(active) && active.value.trim() !== "";
}

/** The composer field a key that lands on a card was meant for: the one typed in within `TYPING_GUARD_MS`. */
export function composerKeyRecent(): HTMLTextAreaElement | undefined {
  const k = lastComposerKey;
  // a click since that key means the person moved on to something else
  return k && k.field.isConnected && lastPointerDown <= k.at && Date.now() - k.at < TYPING_GUARD_MS ? k.field : undefined;
}

/** Puts a character typed at a card back into the composer: focus, caret, then the text as typed (an `input` event follows). */
export function redirectToComposer(field: HTMLTextAreaElement, text: string): void {
  const start = typing?.field === field ? typing.start : field.value.length;
  const end = typing?.field === field ? typing.end : field.value.length;
  field.focus({ preventScroll: true });
  if (document.activeElement === field && (field.selectionStart !== start || field.selectionEnd !== end)) field.setSelectionRange(start, end);
  if (!text) return;
  let done = false;
  try {
    done = typeof document.execCommand === "function" && document.execCommand("insertText", false, text);
  } catch {
    done = false;
  }
  if (!done) {
    field.setRangeText(text, field.selectionStart, field.selectionEnd, "end");
    field.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
  }
  lastComposerKey = { field, at: Date.now() };
}

/**
 * WebKit does not send `blur` when the focused field leaves the document, so the loss can go unseen: before a card looks at the
 * focus, and before a key lands on the page body, the composer that had the focus gets it and its caret back.
 */
function reclaimTyping(): void {
  const mine = typing;
  if (!mine || !mine.field.isConnected) return;
  const active = document.activeElement;
  if (active && active !== document.body) return;
  if (!mine.lost) {
    mine.start = mine.field.selectionStart;
    mine.end = mine.field.selectionEnd;
  }
  mine.field.focus({ preventScroll: true });
  if (document.activeElement !== mine.field) return;
  mine.field.setSelectionRange(mine.start, mine.end);
  mine.lost = false;
}

/**
 * The composer hands its field over: from then on a card never takes the focus while the field has it, and a blur that came from
 * the field leaving the document (not from a click, a Tab or a control taking the focus) is undone, caret included. Returns the
 * cleanup.
 */
export function trackTyping(field: HTMLTextAreaElement): () => void {
  if (!pointerWatched) {
    pointerWatched = true;
    document.addEventListener("pointerdown", () => (lastPointerDown = Date.now()), true);
    document.addEventListener("keydown", reclaimTyping, true);
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const mark = () => {
    clearTimeout(timer);
    typing = { field, start: field.selectionStart, end: field.selectionEnd, lost: false };
  };
  const onKey = (e: KeyboardEvent) => {
    if (!e.metaKey && !e.ctrlKey && !e.altKey) lastComposerKey = { field, at: Date.now() };
  };
  const onSelect = () => {
    if (typing?.field === field && !typing.lost) {
      typing.start = field.selectionStart;
      typing.end = field.selectionEnd;
    }
  };
  const restore = (i: number) => {
    const mine = typing;
    if (!mine || mine.field !== field || !mine.lost) return;
    const active = document.activeElement;
    // someone took the focus on purpose meanwhile (a dialog, another field): the composer is no longer where the person is
    if (active && active !== document.body && active !== field) return void (typing = undefined);
    if (field.isConnected) {
      field.focus({ preventScroll: true });
      if (document.activeElement === field) {
        field.setSelectionRange(mine.start, mine.end);
        mine.lost = false;
        return;
      }
    }
    if (i + 1 < RESTORE_MS.length) timer = setTimeout(() => restore(i + 1), RESTORE_MS[i + 1] - RESTORE_MS[i]);
    else typing = undefined; // the composer is gone for good (another run, a closed pane)
  };
  const onBlur = (e: FocusEvent) => {
    if (typing?.field !== field) return;
    // The window lost the focus: the field is still the active element and gets the keys back with the window.
    if (document.activeElement === field) return;
    const meant = e.relatedTarget instanceof Element || Date.now() - lastPointerDown < 250;
    if (meant) return void (typing = undefined);
    typing = { field, start: field.selectionStart, end: field.selectionEnd, lost: true };
    clearTimeout(timer);
    timer = setTimeout(() => restore(0), 0);
  };
  field.addEventListener("focus", mark);
  field.addEventListener("input", mark);
  field.addEventListener("keydown", onKey);
  field.addEventListener("keyup", onSelect);
  field.addEventListener("select", onSelect);
  field.addEventListener("blur", onBlur);
  if (document.activeElement === field) mark();
  return () => {
    clearTimeout(timer);
    field.removeEventListener("focus", mark);
    field.removeEventListener("input", mark);
    field.removeEventListener("keydown", onKey);
    field.removeEventListener("keyup", onSelect);
    field.removeEventListener("select", onSelect);
    field.removeEventListener("blur", onBlur);
    if (typing?.field === field && !typing.lost) typing = undefined;
    if (lastComposerKey?.field === field) lastComposerKey = undefined;
  };
}

/* ---- Geometry: what "on screen" means for a request ------------------------------------------------------------------------------ */
const EDGE = 1;
/** The margin a revealed card keeps from the edges of the transcript's viewport. The card itself is at most the viewport minus 16 px (`--perm-max`). */
const REVEAL_MARGIN = 6;

interface View {
  top: number;
  bottom: number;
  scroller?: HTMLElement;
}
/** The visible rectangle a card lives in: the client box of the transcript's scroller (the window where there is none). */
function viewOf(card: HTMLElement): View {
  const scroller = card.closest<HTMLElement>(".ui-scroll__viewport") ?? undefined;
  const windowBottom = window.innerHeight || document.documentElement.clientHeight;
  if (!scroller) return { top: 0, bottom: windowBottom };
  const top = scroller.getBoundingClientRect().top + scroller.clientTop;
  return { top: Math.max(top, 0), bottom: Math.min(top + scroller.clientHeight, windowBottom), scroller };
}
const within = (el: Element, top: number, bottom: number) => {
  const r = el.getBoundingClientRect();
  return r.top >= top - EDGE && r.bottom <= bottom + EDGE;
};

/**
 * Real geometry, not scroll arithmetic: the card, its top block (title and what is asked) and its row of actions are all fully
 * inside the visible rectangle of the transcript, and so is the control that would take the focus (inside the card's own
 * scrolling middle too, when it sits there). A transcript with no height (a hidden pane) shows nothing.
 */
export function requestVisible(card: HTMLElement, target?: HTMLElement | null): boolean {
  if (!card.isConnected) return false;
  const view = viewOf(card);
  if (view.scroller && view.scroller.clientHeight <= 0) return false;
  const top = card.querySelector<HTMLElement>(".perm__top");
  const foot = card.querySelector<HTMLElement>(".perm__foot");
  if (!top || !foot) return false;
  const box = card.getBoundingClientRect();
  // the whole card, edges included (it is never taller than the viewport, see `--perm-max`) ...
  if (!within(card, view.top, view.bottom)) return false;
  // ... and, measured on their own, the two parts that must never be out of sight
  for (const el of [top, foot]) {
    // laid out at all (a real transcript never has a card without a height) ...
    if (view.scroller && el.getBoundingClientRect().height <= 0) return false;
    // ... inside the transcript's viewport, and not scrolled out of a card that had to scroll as a whole
    if (!within(el, view.top, view.bottom) || !within(el, box.top, box.bottom)) return false;
  }
  if (target) {
    if (!card.contains(target) || !within(target, view.top, view.bottom)) return false;
    const body = target.closest<HTMLElement>(".perm__body");
    if (body && card.contains(body)) {
      const b = body.getBoundingClientRect();
      if (!within(target, b.top, b.bottom)) return false;
    }
  }
  return true;
}

/** Tells the transcript that a request was scrolled into view, so that it stops pinning the end of the list over it. */
export const REVEAL_EVENT = "transcript:reveal";

/**
 * Brings a request into view: the WHOLE card inside the viewport of the transcript (a card is never taller than that, see
 * `--perm-max`), and the control that takes the focus inside the card's own scrolling middle. It only scrolls; whether the
 * card really is on screen afterwards is `requestVisible`'s business.
 */
export function revealRequest(card: HTMLElement, target?: HTMLElement | null): void {
  const view = viewOf(card);
  if (view.scroller) {
    const r = card.getBoundingClientRect();
    // nothing to bring into view in a pane that is hidden or a row that has no layout yet
    if (view.scroller.clientHeight <= 0 || r.height <= 0) return;
    let delta = 0;
    if (r.top < view.top + REVEAL_MARGIN) delta = r.top - view.top - REVEAL_MARGIN;
    else if (r.bottom > view.bottom - REVEAL_MARGIN) delta = Math.min(r.bottom - view.bottom + REVEAL_MARGIN, r.top - view.top - REVEAL_MARGIN);
    if (Math.abs(delta) >= 1) {
      view.scroller.scrollTop += delta;
      view.scroller.dispatchEvent(new CustomEvent(REVEAL_EVENT));
    }
  } else card.scrollIntoView?.({ block: "nearest" });
  const body = target?.closest<HTMLElement>(".perm__body");
  if (target && body && card.contains(body)) {
    const b = body.getBoundingClientRect();
    const t = target.getBoundingClientRect();
    if (t.top < b.top) body.scrollTop += t.top - b.top;
    else if (t.bottom > b.bottom) body.scrollTop += Math.min(t.bottom - b.bottom, t.top - b.top);
  }
}

/* ---- Focus: only on a request that is on screen, and never straight under a key that is already on its way ---------------------- */
/** For this long after a card's control got the focus from the program, Enter and Space on the card's buttons do nothing. */
export const KEY_GUARD_MS = 600;
const guardedUntil = new WeakMap<HTMLElement, number>();
export const keyGuarded = (card: HTMLElement | undefined): boolean => !!card && Date.now() < (guardedUntil.get(card) ?? 0);
/** A click that a key made (Enter or Space on the button) while the card is still guarded; a pointer click always counts. */
export const keyClickTooSoon = (card: HTMLElement | undefined, e?: { detail?: number }): boolean => !!e && e.detail === 0 && (keyGuarded(card) || !!composerKeyRecent());

const isActivation = (e: KeyboardEvent) => e.key === "Enter" || e.key === " " || e.key === "Spacebar";
const onButton = (e: KeyboardEvent) => e.target instanceof Element && !!e.target.closest("button, [role='button'], [role='radio']");
/**
 * The key handlers of a request card. Enter and Space that arrive within `KEY_GUARD_MS` of the card taking the focus were
 * pressed for something else (the previous card, the composer): they are swallowed, key-up included, and so is a key that is
 * held down and repeats. Pointer clicks are not touched.
 */
export function guardKeys(card: () => HTMLElement | undefined): { down: (e: KeyboardEvent) => boolean; up: (e: KeyboardEvent) => void } {
  const swallowed = new Set<string>();
  const stop = (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
  };
  return {
    /** True when the key was swallowed. */
    down: (e) => {
      // typed for the composer a moment ago: the key goes back there, whatever has the focus now
      const field = composerKeyRecent();
      const printable = e.key.length === 1 && !e.metaKey && !e.ctrlKey && !e.altKey;
      if (field && (printable || e.key === "Enter") && e.target instanceof Element && !field.contains(e.target)) {
        swallowed.add(e.key);
        stop(e);
        if (!e.repeat || printable) redirectToComposer(field, printable ? e.key : "");
        return true;
      }
      if (!isActivation(e) || !onButton(e)) return false;
      if (!e.repeat && !keyGuarded(card())) return false;
      swallowed.add(e.key);
      stop(e);
      return true;
    },
    up: (e) => {
      if (swallowed.delete(e.key) || (isActivation(e) && onButton(e) && keyGuarded(card()))) stop(e);
    },
  };
}

/** A control of a card the person is already working in (the second step of a stop and back): brought into view, then focused. */
export function focusInCard(card: HTMLElement | undefined, el: HTMLElement | null | undefined): void {
  if (!card?.isConnected || !el) return;
  revealRequest(card, el);
  el.focus({ preventScroll: true });
}

/** When the checks run after the first reveal: the transcript measures its rows and pins its end during the first few frames. */
const SETTLE_MS = [100, 250, 500, 900];
/** After the focus moved: the control that has it is looked at again, in case the list still moved under it. */
const RECHECK_MS = [250, 700];
let flight: { card: HTMLElement; cancel: () => void } | undefined;

/** May a card take the focus now? Not from a draft that is being typed, not from another open request, not from the rest of the app. */
function focusIsFree(card: HTMLElement): boolean {
  if (personIsTyping()) return false;
  const active = document.activeElement;
  if (!active || active === document.body || card.contains(active)) return true;
  const other = active.closest("section.perm");
  if (other && other !== card) return false;
  return !!active.closest(".chat");
}

/**
 * The one way a card's control gets the focus, for a new request and for the next one after an answer alike: reveal the whole
 * card, wait until the transcript has settled, check with real geometry that the top block, the actions and the control are on
 * screen, and only then focus (which starts the key guard). When that cannot be had (a pane that is too short, a card that is not
 * rendered), no button is focused: `otherwise` runs instead, and without it the focus stays where it is.
 */
function approach(card: HTMLElement, otherwise?: () => void): void {
  flight?.cancel();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let cancelled = false;
  const mine = { card, cancel: () => ((cancelled = true), clearTimeout(timer)) };
  flight = mine;
  const done = () => {
    if (flight === mine) flight = undefined;
  };
  const giveUp = () => (done(), otherwise?.());
  const target = () => card.querySelector<HTMLElement>("[data-primary]");
  const watch = (i: number, el: HTMLElement) => {
    if (i >= RECHECK_MS.length) return done();
    timer = setTimeout(() => {
      if (cancelled || document.activeElement !== el) return done();
      if (!requestVisible(card, el)) {
        revealRequest(card, el);
        // still not on screen: a focused button nobody can see must not exist
        if (!requestVisible(card, el)) return done(), otherwise ? otherwise() : el.blur();
      }
      watch(i + 1, el);
    }, RECHECK_MS[i] - (RECHECK_MS[i - 1] ?? 0));
  };
  let seen = false;
  const step = (i: number) => {
    if (cancelled) return;
    const el = target();
    if (!card.isConnected || !el) return giveUp();
    if (!focusIsFree(card)) return done();
    if (requestVisible(card, el)) {
      // on screen twice in a row with nothing scrolled in between: settled
      if (seen) {
        guardedUntil.set(card, Date.now() + KEY_GUARD_MS);
        el.focus({ preventScroll: true });
        return watch(0, el);
      }
      seen = true;
    } else {
      seen = false;
      revealRequest(card, el);
      seen = requestVisible(card, el);
    }
    if (i >= SETTLE_MS.length) return giveUp();
    timer = setTimeout(() => step(i + 1), SETTLE_MS[i] - (SETTLE_MS[i - 1] ?? 0));
  };
  step(0);
}

/**
 * A new request takes focus once (rows are virtualised and remount while scrolling), unless you are typing or another request
 * already has the focus: then it waits. Focus on the page body or anywhere in the chat panel without a draft counts as "not typing".
 */
export function focusRequest(reqId: string, card: HTMLElement | undefined): void {
  if (!card?.isConnected || focused.has(reqId)) return;
  reclaimTyping();
  if (!focusIsFree(card)) return;
  // one request at a time: the first one that asked is being brought into view
  if (flight && flight.card !== card && flight.card.isConnected) return;
  focused.add(reqId);
  approach(card);
}

/** Runs `fn` once `el` is in the document (a `<Suspense>` above the run can take the whole view out for a moment). */
function whenAttached(el: HTMLElement, fn: () => void, i = 0): void {
  if (el.isConnected) return fn();
  if (i + 1 < RESTORE_MS.length) setTimeout(() => whenAttached(el, fn, i + 1), RESTORE_MS[i + 1] - RESTORE_MS[i]);
}

/**
 * After an answer, focus goes to the next open request (the same way a new one gets it: revealed, checked, then focused), else
 * back to the composer, so the next Tab does not restart at the top of the app. `toComposer` (Escape) skips the other requests.
 */
export function refocusAfterAnswer(card: HTMLElement | undefined, toComposer = false): void {
  if (!card?.contains(document.activeElement)) return;
  const root = card.closest<HTMLElement>(".chat");
  if (!root) return;
  flight?.cancel();
  const composer = () => root.querySelector<HTMLElement>(".composer textarea")?.focus({ preventScroll: true });
  // A timer, not a frame: a covered window gets no animation frames, and the focus must not wait for one.
  setTimeout(
    () =>
      whenAttached(root, () => {
        const next = toComposer ? undefined : [...root.querySelectorAll<HTMLElement>("section.perm")].find((c) => c !== card && !card.contains(c) && c.querySelector("[data-primary]"));
        if (next) approach(next, composer);
        else composer();
      }),
    0,
  );
}

/** True when the element's content is taller than its box (a clamped target line, a middle that scrolls). */
function watchOverflow(el: HTMLElement, set: (over: boolean) => void): void {
  if (typeof ResizeObserver === "undefined") return;
  const ro = new ResizeObserver(() => set(el.scrollHeight > el.clientHeight + 1));
  ro.observe(el);
  for (const child of el.children) ro.observe(child);
  onCleanup(() => ro.disconnect());
}
let cueSeq = 0;
/**
 * The pieces every request card shares: whether its target line is cut, whether its middle scrolls, and whether there is more
 * of the middle below what shows (the "Scroll for more" cue, which the middle's region names as its description).
 */
export function createCardState() {
  const [clipped, setClipped] = createSignal(false);
  const [scrolls, setScrolls] = createSignal(false);
  const [atEnd, setAtEnd] = createSignal(true);
  const cueId = `perm-more-${++cueSeq}`;
  const body = (el: HTMLElement) => {
    const check = () => setAtEnd(el.scrollTop + el.clientHeight >= el.scrollHeight - 2);
    watchOverflow(el, (over) => (setScrolls(over), check()));
    el.addEventListener("scroll", check, { passive: true });
  };
  const more = () => scrolls() && !atEnd();
  return { clipped, scrolls, more, cueId, target: (el: HTMLElement) => watchOverflow(el, setClipped), body };
}

/** The cue under a scrolling middle that has more below: a fade on the middle (CSS, `data-more`) and these words. */
export function MoreBelow(props: { state: ReturnType<typeof createCardState> }) {
  return (
    <Show when={props.state.more()}>
      <p class="perm__more" id={props.state.cueId} data-testid="perm-more">
        {t("chat.perm.more")}
      </p>
    </Show>
  );
}

/** The last folder name of a path (the file a secret card is about, the repository it belongs to). */
const lastSegment = (p: string): string => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

/** The part of a card's scope after its rule ids (`exec.auto.network: curl ...` -> `curl ...`). */
const afterRule = (scope: string): string => {
  const i = scope.indexOf(": ");
  return i < 0 ? scope : scope.slice(i + 2);
};

/** What a card is about, in the words of the sentence: the file name for a file, the exact CLI reason for a prompt, the command or the tool
 * for a refusal a person may lift, the role for a capped role. */
export const stopWhat = (c: ConfirmOffer): string => {
  switch (c.kind) {
    case "cliPrompt":
      return c.scope;
    case "command":
    case "tool":
    case "computer":
      return afterRule(c.scope);
    case "roleCap":
      return c.role ?? "";
    default:
      return lastSegment(c.scope);
  }
};
const STOP_VERB = { secretFile: "read", secretEdit: "edit", cliPrompt: "cli", command: "cmd", tool: "tool", roleCap: "role", computer: "computer" } as const satisfies Record<ConfirmOffer["kind"], string>;
const stopVerb = (c: ConfirmOffer) => STOP_VERB[c.kind];
/** The kinds of "ask more, block less": a refusal of a rule, not a secret file or a CLI prompt. */
export const isAskableKind = (k: ConfirmOffer["kind"]): boolean => k === "command" || k === "tool" || k === "roleCap" || k === "computer";

/** Why a refusal of this rule is put to the person: one sentence per family of rules. */
export function ruleFamily(rule: string): "outside" | "network" | "unjudgeable" | "destructive" | "env" | "lockfile" | "tool" | "unknownTool" | "subagent" | "role" {
  if (/outside/.test(rule)) return "outside";
  if (rule.startsWith("net.") || rule === "exec.auto.network") return "network";
  if (rule === "exec.auto.destructive") return "destructive";
  if (rule === "exec.auto.env-override") return "env";
  if (rule.startsWith("fs.protected")) return "lockfile";
  if (rule === "other.state-change") return "tool";
  if (rule === "other.auto.unknown-tool") return "unknownTool";
  if (rule === "other.subagent") return "subagent";
  if (rule.startsWith("exec.auto.")) return "unjudgeable";
  return "role";
}

/** A "like this" pattern in words: what must be the same, and in which folder. */
export function likeText(p: LikePattern): string {
  const head = p.head.map((h) => h.replace(/^net:/, "").replace(/^env:/, "")).join(" ");
  return p.dir ? t("stops.like.in", { what: head || t(`stops.like.kind.${p.kind}` as MessageKey), dir: p.dir }) : head;
}

/** "You allowed reading .env once": the log line for a tier-2 card that was allowed, whether a card or a standing grant did it. */
export function stopDoneWording(p: { confirm?: ConfirmOffer; outcome?: string; grant?: string | null; by?: string }): string | undefined {
  if (!p.confirm || p.outcome !== "allow" || !p.grant) return undefined;
  // "Allow everything for this session" let this one through (a card, or a question of the mode)
  if (p.grant === "all" && p.by === "saved") return t("stops.done.all.used", { what: stopWhat(p.confirm) });
  if (p.grant === "all") return t("stops.done.all.given");
  // A standing grant ("for this run", "like this") that let one more call through: name what was used.
  if ((p.grant === "run" || p.grant === "like") && p.by === "saved") return t(`stops.done.${stopVerb(p.confirm)}.used` as MessageKey, { what: stopWhat(p.confirm) });
  // The card the person answered: a run-wide answer names the kind, never a file that was not on a card.
  if (p.grant === "run" && p.confirm.kind !== "cliPrompt") return t(`stops.done.${stopVerb(p.confirm)}.run` as MessageKey);
  return t(`stops.done.${stopVerb(p.confirm)}.${p.grant}` as MessageKey, { what: stopWhat(p.confirm) });
}

const DECISION_BY_YOU = { allowOnce: "chat.resolved.allowOnce", allowRun: "modes.resolved.allowSession", allowAlways: "chat.resolved.allowAlways", allowEverything: "modes.resolved.allowEverything", deny: "chat.resolved.denyYou" } as const satisfies Record<PermissionDecision, MessageKey>;
/** One sentence for a resolved request, worded by who decided. */
export function resolvedWording(p: Pick<PermissionItem, "outcome" | "by" | "decision" | "withdrawn"> & Partial<Pick<PermissionItem, "refusal">>): string {
  if (p.outcome === "cancelled") return t("chat.resolved.cancelled");
  if (p.withdrawn) return t("modes.resolved.withdrawn");
  const allowed = p.outcome === "allow";
  switch (p.by) {
    case "hardStop":
      // the CLI's own prompt that an unattended run cannot answer is not one of the IDE's hard stops
      if (p.refusal?.rule === "cli.prompt-denied") return t("chat.resolved.cliPrompt");
      return t("chat.resolved.hardStop");
    case "roleDeny":
      // the run's own rules (what Automatic judges inside the run's folders) are not the role's: say which one declined
      return t(p.refusal?.rule && !isRoleRule(p.refusal.rule) ? "chat.resolved.runDeny" : "chat.resolved.roleDeny");
    case "failClosed":
      return t("chat.resolved.failClosed");
    case "saved":
      return t(allowed ? "chat.resolved.savedAllow" : "chat.resolved.savedDeny");
    default:
      return t(p.decision ? DECISION_BY_YOU[p.decision] : allowed ? "chat.resolved.allowYou" : "chat.resolved.denyYou");
  }
}

/** The summary names the command in backticks; plain text reads better in a sentence. */
const plain = (s: string) => s.replace(/`/g, "");
const squash = (s: string) => plain(s).replace(/\s+/g, " ").trim().replace(/…$/, "");

/**
 * For a shell command the summary is whatever description the model wrote, which the model (or a prompt injection in a
 * file it read) controls. The real command is the headline; the description is shown only as the agent's own words.
 * Returns undefined when the summary just repeats the command.
 */
export function agentWording(command: string | undefined, summary: string): string | undefined {
  if (!command) return undefined;
  const said = squash(summary);
  const cmd = squash(command);
  return !said || cmd.startsWith(said) || said.includes(cmd) ? undefined : plain(summary);
}

const SCOPE_KEY = { exec: "modes.sessionAllow.exec", net: "modes.sessionAllow.net", mcp: "modes.sessionAllow.mcp", write: "modes.sessionAllow.write", peer: "modes.sessionAllow.peer", like: "modes.sessionAllow.like" } as const satisfies Record<SessionAllowKind, MessageKey>;
const SCOPE_MARK = "\u0001";

/** What "allow always in this session" allows, as a sentence; the scope sits apart so the card can set it in code type. */
export function scopeSentence(offer: SessionAllowOffer): { before: string; scope?: string; after?: string; text: string } {
  const [before, after] = t(SCOPE_KEY[offer.kind], { scope: SCOPE_MARK }).split(SCOPE_MARK);
  // a "like this" pattern is shown as the pattern, in words (program, subcommand and options in a folder)
  const shown = offer.kind === "like" && offer.like ? likeText(offer.like) : offer.scope;
  return { before, ...(after === undefined ? {} : { scope: shown, after }), text: t(SCOPE_KEY[offer.kind], { scope: shown }) };
}

/** The tool of a run that asks to message another run of the same person; the target travels in `argv`. */
export const PEER_SEND_TOOL = "mcp__intely-peer__peer_send";

export function PermissionCard(props: { item: PermissionItem; onAnswer: (decision: PermissionDecision, extra?: { feedback?: string; confirmBroad?: boolean }) => void; /** The run's role table: marks a request from a role that comes from a repository. */ delegates?: DelegateInfo[]; /** The title of one of the person's runs (for the peer-message card). */ runTitle?: (id: string) => string | undefined }) {
  let card: HTMLElement | undefined;
  /** The delegate that asks, when one does (the lead has no actor). */
  const actor = () => intentActor(props.item.intent);
  const fromRepo = () => props.delegates?.find((d) => d.name === actor()?.role)?.scope === "repo";
  const risk = () => RISK[props.item.intent.class];
  const offered = () => DECISIONS.filter((d) => props.item.options.includes(d.id));
  /** A command or a write that cannot be allowed for the session (a script, a shell construct, a file that runs code) says so. */
  const onceOnly = () => !props.item.confirm && !props.item.options.includes("allowRun") && (props.item.intent.class === "exec" || props.item.intent.class === "write");
  const scope = () => (props.item.options.includes("allowRun") && props.item.sessionAllow ? scopeSentence(props.item.sessionAllow) : undefined);
  const scopeId = () => `perm-scope-${props.item.reqId}`;
  /** The command that will run: shown first and in full for a shell call. */
  const command = () => props.item.intent.rawCommand?.trim() || undefined;
  const said = () => agentWording(command(), props.item.intent.summary);
  /** The run a peer message would go to: its title when the list knows it, else its id. */
  const peerTarget = () => {
    if (props.item.intent.tool !== PEER_SEND_TOOL) return undefined;
    const id = props.item.intent.argv?.[0] ?? "";
    return id ? (props.runTitle?.(id) ?? id) : "?";
  };
  const paths = () => (props.item.intent.paths ?? []).filter((p) => !props.item.intent.summary.includes(p));
  const keys = guardKeys(() => card);
  const state = createCardState();
  const answer = (d: PermissionDecision, extra?: { feedback?: string; confirmBroad?: boolean }, toComposer = false) => {
    refocusAfterAnswer(card, toComposer); // before the answer: the card can leave the DOM as soon as it is sent
    if (extra) props.onAnswer(d, extra);
    else props.onAnswer(d);
  };
  // ---- tier 2: a stop the person may lift (secret file of the project, Claude CLI prompt) ----
  const stop = () => props.item.confirm;
  /** The second click: "run" for every secret file of the run, "all" for everything in this session. */
  const [confirming, setConfirming] = createSignal<"" | "run" | "all">("");
  /** When the second step opened: the Yes of it is dead for `KEY_GUARD_MS`, a double-click on the button that opened it (or a click that was
   *  on its way to a button that sat where Yes sits now) must not be the second confirmation. */
  const [stepAt, setStepAt] = createSignal(0);
  const yesTooSoon = () => Date.now() - stepAt() < KEY_GUARD_MS;
  const [note, setNote] = createSignal("");
  const stopOffers = (id: PermissionDecision) => props.item.options.includes(id);
  /** A secret needs a second click for the run-wide choice (it covers every secret file of the run); a CLI reason does not. */
  const runIsBroad = () => stop()?.kind === "secretFile" || stop()?.kind === "secretEdit";
  /** The buttons of a stop, in the order of the row: Deny (the filled, focused default), Allow once, like this / the run-wide choice, everything. */
  const stopDecisions = () => (["deny", "allowOnce", "allowRun", "allowEverything"] as const).filter(stopOffers);
  /** Into the second step and back: the focus goes to Cancel, and back to Deny (or the first allow); never to a button that allows. */
  const toStep = (on: "" | "run" | "all") => {
    setConfirming(on);
    setStepAt(on ? Date.now() : 0);
    queueMicrotask(() => focusInCard(card, card?.querySelector<HTMLElement>(on ? "[data-stop-cancel]" : "[data-primary]")));
  };
  const askRun = () => (runIsBroad() ? toStep("run") : answer("allowRun"));
  /** The yes of the second step. */
  const confirmYes = () => (confirming() === "all" ? answer("allowEverything", { confirmBroad: true }) : answer("allowRun", { confirmBroad: true }));
  const denyStop = (toComposer = false) => answer("deny", note().trim() ? { feedback: note().trim() } : undefined, toComposer);
  /** The button a new request puts the focus on: Deny on a stop; else the first allow that is offered (Deny when nothing else is). */
  const primary = () => (stop() ? "deny" : (offered().find((d) => d.id !== "deny") ?? offered()[0])?.id);
  /** What is asked, in one piece: the line under the title shows its start, and all of it when it fits. */
  const summary = () => (actor() ? t("runs.actorAsks", { role: actor()!.role, summary: plain(props.item.intent.summary) }) : plain(props.item.intent.summary));
  const stopAsk = (c: ConfirmOffer) => t(`stops.ask.${c.kind}` as MessageKey, { what: stopWhat(c) });
  const asked = () => {
    const c = stop();
    if (c) return (actor() ? `${t("stops.who", { role: actor()!.role })}: ` : "") + stopAsk(c);
    const run = peerTarget();
    return command() ?? (run ? t("peer.card.ask", { run }) : summary());
  };
  const stopLabel = (d: "deny" | "allowOnce" | "allowRun" | "allowEverything", c: ConfirmOffer) =>
    d === "deny" ? t("stops.deny") : d === "allowOnce" ? t("stops.once") : d === "allowEverything" ? (c.kind === "computer" ? t("computer.card.everything") : t("modes.allowEverything")) : isAskableKind(c.kind) ? t("stops.run.like") : t(`stops.run.${c.kind}` as MessageKey);
  const confirmId = () => `perm-confirm-${props.item.reqId}`;
  return (
    <Show
      when={!props.item.outcome}
      fallback={
        <div class="perm perm--done" data-outcome={props.item.outcome} role="status">
          <Icon icon={props.item.outcome === "allow" ? ShieldCheck : props.item.outcome === "deny" ? Ban : TriangleAlert} size={14} />
          <span class="perm__done-text">
            <Show when={actor()}>{(a) => <strong class="perm__actor">{a().role}: </strong>}</Show>
            <Show
              when={stopDoneWording(props.item)}
              fallback={
                <>
                  {resolvedWording(props.item)}{props.item.withdrawn ? " · " : ": "}
                  <span class="ui-mono">{props.item.intent.summary}</span>
                </>
              }
            >
              {(line) => <span data-testid="stop-done">{line()}</span>}
            </Show>
            <Show when={props.item.outcome === "deny" && props.item.refusal}>
              {(r) => (
                <span class="perm__why" title={r().reason}>
                  {refusalHeadline(r())}
                </span>
              )}
            </Show>
          </span>
        </div>
      }
    >
      {/* Three parts: the top (title and what is asked) and the foot (the buttons) never scroll, the middle does; the card is never
          taller than the transcript's viewport (`--perm-max`), so whenever the card is on screen all three are. */}
      <section
        ref={(el) => {
          card = el;
          requestAnimationFrame(() => focusRequest(props.item.reqId, el));
        }}
        class="perm"
        role="group"
        aria-label={stop() ? t("stops.title") : t("chat.perm.aria")}
        data-class={props.item.intent.class}
        data-stop={stop()?.kind}
        onKeyDown={(e) => {
          if (keys.down(e)) return;
          if (e.key !== "Escape") return;
          if (confirming()) {
            // Escape on the second confirmation backs out of it; it never allows anything
            e.preventDefault();
            e.stopPropagation();
            toStep("");
          } else if (offered().some((d) => d.id === "deny")) {
            e.preventDefault();
            e.stopPropagation();
            if (stop()) denyStop(true);
            else answer("deny", undefined, true);
          }
        }}
        onKeyUp={keys.up}
      >
        <div class="perm__top">
          <header class="perm__head">
            <span class="perm__tile" aria-hidden="true">
              <Icon icon={ShieldAlert} size={16} />
            </span>
            <span class="perm__titles">
              <span class="perm__title">{stop() ? t("stops.title") : t("chat.perm.title")}</span>
              <span class="perm__explain">{risk().label}</span>
            </span>
            <Show when={actor()}>
              {(a) => (
                <Badge size="sm" tone={fromRepo() ? "warn" : "neutral"} title={fromRepo() ? t("roles.trust.fromRepo") : undefined}>
                  {a().role}
                  <Show when={fromRepo()}> · {t("roles.trust.fromRepoShort")}</Show>
                </Badge>
              )}
            </Show>
          </header>
          <Switch>
            <Match when={stop()}>
              {(c) => (
                <p class="perm__summary perm__stop-ask perm__target">
                  <span class="perm__clamp" ref={state.target} data-testid="stop-ask">
                    <Show when={actor()}>{(a) => <strong class="perm__actor">{t("stops.who", { role: a().role })}: </strong>}</Show>
                    {stopAsk(c())}
                  </span>
                </p>
              )}
            </Match>
            <Match when={command()}>
              {(c) => <pre class="perm__code perm__code--cmd perm__target ui-mono ui-selectable" aria-label={t("chat.perm.command")}><span class="perm__clamp" ref={state.target}>{c()}</span></pre>}
            </Match>
            <Match when={peerTarget()}>{(run) => <p class="perm__summary perm__target" data-testid="peer-ask"><span class="perm__clamp" ref={state.target}>{t("peer.card.ask", { run: run() })}</span></p>}</Match>
            <Match when={true}>
              <p class="perm__summary perm__target"><span class="perm__clamp" ref={state.target}>{summary()}</span></p>
            </Match>
          </Switch>
        </div>
        <div class="perm__body" ref={state.body} data-more={state.more() ? "" : undefined} tabindex={state.scrolls() ? 0 : undefined} role={state.scrolls() ? "region" : undefined} aria-label={state.scrolls() ? t("chat.perm.details") : undefined} aria-describedby={state.more() ? state.cueId : undefined}>
          <Show
            when={!confirming()}
            fallback={
              <p class="perm__note perm__confirm-q" id={confirmId()} data-testid="stop-confirm" data-step={confirming()}>
                {confirming() === "all" ? t("modes.everything.q") : stop() ? t(`stops.confirm.q.${stop()!.kind}` as MessageKey) : ""}
              </p>
            }
          >
            {/* the line in the top was cut (a long path, a long command): all of it is here, where it can be scrolled and selected */}
            <Show when={state.clipped()}>
              <Show when={!stop()} fallback={<p class="perm__summary perm__full ui-selectable" aria-label={t("chat.perm.full")}>{asked()}</p>}>
                <pre class="perm__code perm__full ui-mono ui-selectable" aria-label={t("chat.perm.full")}>{asked()}</pre>
              </Show>
            </Show>
            <Show when={stop()}>
              {(c) => (
                <>
                  <p class="perm__note" data-testid="stop-why">
                    {isAskableKind(c().kind) ? t(`stops.why.family.${c().kind === "roleCap" ? "role" : ruleFamily(c().rule)}` as MessageKey, { role: c().role ?? "" }) : t(`stops.why.${c().kind}` as MessageKey)}
                  </p>
                  <Show when={c().kind === "secretFile" || c().kind === "secretEdit"}>
                    <p class="perm__code perm__stop-path ui-mono ui-selectable" title={c().scope} data-testid="stop-path">{c().scope}</p>
                  </Show>
                  <Show when={c().kind !== "secretFile" && c().kind !== "secretEdit" && command()}>
                    {(cmd) => <pre class="perm__code perm__code--cmd ui-mono ui-selectable" aria-label={t("chat.perm.command")}>{cmd()}</pre>}
                  </Show>
                  <Show when={c().kind === "tool" || (c().kind === "roleCap" && !command())}>
                    <p class="perm__code perm__stop-path ui-mono ui-selectable" title={afterRule(c().scope)} data-testid="stop-path">{afterRule(c().scope)}</p>
                  </Show>
                  <Show when={(c().kind === "secretFile" || c().kind === "secretEdit") && stopOffers("allowRun")}>
                    <p class="perm__note" data-testid="stop-reach">{t(`stops.reach.${c().kind}` as MessageKey)}</p>
                  </Show>
                  <Show when={c().like}>
                    {(p) => (
                      <p class="perm__scope" data-testid="stop-like">
                        {t("stops.like.covers")} <code title={JSON.stringify(p())}>{likeText(p())}</code>
                      </p>
                    )}
                  </Show>
                  <Show when={!stopOffers("allowOnce") && stopOffers("deny")}>
                    <p class="perm__note" role="note" data-testid="stop-phone">{t("stops.phone")}</p>
                  </Show>
                </>
              )}
            </Show>
            <Show when={!stop()}>
              <Show when={props.item.peer}>
                {(pc) => (
                  <div class="perm__peer" data-testid="peer-card" data-riskier={pc().riskier ? "" : undefined}>
                    <p class="perm__peer-who">{t("peer.card.target", { title: pc().title, where: pc().location, mode: t(MODE_META[pc().mode].label) })}</p>
                    <Show when={pc().riskier}>
                      <p class="perm__peer-warn" role="note">{t("peer.card.riskier")}</p>
                    </Show>
                    <pre class="perm__code ui-mono ui-selectable" aria-label={t("peer.card.text")}>{pc().text}</pre>
                  </div>
                )}
              </Show>
              <Show when={!peerTarget() && said()}>{(text) => <p class="perm__said">{t("chat.perm.said", { text: text() })}</p>}</Show>
              <Show when={paths().length}>
                <ul class="perm__paths ui-mono">
                  <For each={paths()}>{(p) => <li title={p}>{p}</li>}</For>
                </ul>
              </Show>
              <Show when={props.item.intent.url}>{(url) => <pre class="perm__code ui-mono ui-selectable">{url()}</pre>}</Show>
              <Show when={scope()}>
                {(sc) => (
                  <p class="perm__scope" id={scopeId()}>
                    {sc().before}
                    <Show when={sc().after !== undefined}>
                      <code>{sc().scope}</code>
                      {sc().after}
                    </Show>
                  </p>
                )}
              </Show>
              <Show when={onceOnly()}>
                <p class="perm__note">{t("modes.perm.onceOnly")}</p>
              </Show>
            </Show>
            <Show when={stop() && stopOffers("deny")}>
              <Input size="sm" aria-label={t("stops.note")} placeholder={t("stops.note")} value={note()} onInput={(e) => setNote(e.currentTarget.value)} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); denyStop(); } }} />
            </Show>
          </Show>
        </div>
        <div class="perm__foot">
          <MoreBelow state={state} />
          <Switch>
            <Match when={confirming()}>
              <div class="perm__actions" role="alertdialog" aria-labelledby={confirmId()}>
                <Button size="xl" variant="secondary" data-stop-cancel="" onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || toStep("")}>{t("stops.confirm.cancel")}</Button>
                <Button size="xl" variant="secondary" data-testid="stop-confirm-yes" aria-describedby={confirmId()} onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || yesTooSoon() || confirmYes()}>
                  {confirming() === "all" ? t("modes.everything.yes") : t("stops.confirm.yes")}
                </Button>
              </div>
            </Match>
            <Match when={stop()}>
              {(c) => (
                <div class="perm__actions" data-testid="stop-actions">
                  <For each={stopDecisions()}>
                    {(d) => (
                      <Button
                        size="xl"
                        variant={d === "deny" ? "primary" : "secondary"}
                        class={d === "deny" ? "perm__deny" : undefined}
                        data-primary={d === "deny" ? "" : undefined}
                        data-testid={d === "allowRun" ? "stop-run" : d === "allowEverything" ? "perm-all" : undefined}
                        title={d === "deny" ? t("stops.denyTip") : d === "allowEverything" ? (stop()?.kind === "computer" ? t("computer.card.everythingTip") : t("modes.allowEverythingTip")) : undefined}
                        onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || (d === "deny" ? denyStop() : d === "allowOnce" ? answer("allowOnce") : d === "allowEverything" ? (stop()?.kind === "computer" ? answer("allowEverything") : toStep("all")) : askRun())}
                      >
                        {stopLabel(d, c())}
                      </Button>
                    )}
                  </For>
                </div>
              )}
            </Match>
            <Match when={true}>
              <div class="perm__actions">
                <For each={offered()}>
                  {(d) => (
                    <Button
                      size="xl"
                      variant={d.variant}
                      class={d.id === "deny" ? "perm__deny" : undefined}
                      data-primary={d.id === primary() ? "" : undefined}
                      title={d.id === "deny" ? t("chat.withEsc", { tip: t(d.title) }) : d.id === "allowRun" && scope() ? scope()!.text : t(d.title)}
                      aria-describedby={d.id === "allowRun" && scope() ? scopeId() : undefined}
                      data-testid={d.id === "allowEverything" ? "perm-all" : undefined}
                      onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || (d.id === "allowEverything" ? toStep("all") : answer(d.id))}
                    >
                      {t(d.label)}
                    </Button>
                  )}
                </For>
              </div>
            </Match>
          </Switch>
          <Show when={props.item.error}>{(e) => <p class="perm__error" role="alert">{modeErrorText(e().code, e().message)}</p>}</Show>
        </div>
      </section>
    </Show>
  );
}

export function QuestionCard(props: { item: QuestionItem; onAnswer: (answer: QuestionAnswer) => void }) {
  let card: HTMLElement | undefined;
  const [picked, setPicked] = createSignal<string[]>([]);
  const [text, setText] = createSignal("");
  const toggle = (id: string) => setPicked((cur) => (props.item.multi ? (cur.includes(id) ? cur.filter((x) => x !== id) : [...cur, id]) : [id]));
  const canSend = () => picked().length > 0 || text().trim() !== "";
  const keys = guardKeys(() => card);
  const state = createCardState();
  const submit = (e?: MouseEvent) => {
    if (!canSend() || keyClickTooSoon(card, e)) return;
    refocusAfterAnswer(card);
    props.onAnswer({ optionIds: picked(), text: text().trim() || undefined });
  };
  // A single choice is a radio group: one tab stop (the picked option, else the first), arrows move and pick.
  const tabbable = (id: string, i: number) => props.item.multi || (picked().length ? picked()[0] === id : i === 0);
  const onOptionKey = (e: KeyboardEvent, i: number) => {
    if (props.item.multi || !e.key.startsWith("Arrow")) return;
    const n = props.item.options.length;
    const step = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const next = (i + step + n) % n;
    setPicked([props.item.options[next].id]);
    card?.querySelectorAll<HTMLElement>(".q__option")[next]?.focus();
  };
  const answered = () => props.item.answer;
  const answerLabel = () => {
    const a = props.item.answer;
    if (!a) return "";
    const labels = a.optionIds.map((id) => props.item.options.find((o) => o.id === id)?.label ?? id);
    return [...labels, ...(a.text ? [a.text] : [])].join(", ");
  };
  return (
    <Show
      when={!answered() && !props.item.cancelled}
      fallback={
        <div class="perm perm--done" role="status">
          <Icon icon={CircleQuestionMark} size={14} />
          <span class="perm__done-text">
            {props.item.prompt} <strong>{props.item.cancelled ? t("chat.q.notAnswered") : answerLabel()}</strong>
          </span>
        </div>
      }
    >
      <section
        ref={(el) => {
          card = el;
          requestAnimationFrame(() => focusRequest(props.item.reqId, el));
        }}
        class="perm q"
        role="group"
        aria-label={t("chat.q.aria")}
        onKeyDown={keys.down}
        onKeyUp={keys.up}
      >
        <div class="perm__top">
          <header class="perm__head">
            <span class="perm__tile" aria-hidden="true">
              <Icon icon={CircleQuestionMark} size={16} />
            </span>
            <span class="perm__titles">
              <span class="perm__title">{t("chat.q.title")}</span>
            </span>
          </header>
          <p class="perm__summary perm__target"><span class="perm__clamp" ref={state.target}>{props.item.prompt}</span></p>
        </div>
        <div class="perm__body" ref={state.body} data-more={state.more() ? "" : undefined} aria-describedby={state.more() ? state.cueId : undefined}>
          <Show when={state.clipped()}>
            <p class="perm__summary perm__full ui-selectable" aria-label={t("chat.perm.full")}>{props.item.prompt}</p>
          </Show>
          <div class="q__options" role={props.item.multi ? "group" : "radiogroup"} aria-label={t("chat.q.options")}>
            <For each={props.item.options}>
              {(o, i) => (
                <Button
                  class="q__option"
                  variant="secondary"
                  size="md"
                  role={props.item.multi ? undefined : "radio"}
                  aria-checked={props.item.multi ? undefined : picked().includes(o.id)}
                  aria-pressed={props.item.multi ? picked().includes(o.id) : undefined}
                  tabIndex={tabbable(o.id, i()) ? 0 : -1}
                  data-primary={i() === 0 ? "" : undefined}
                  data-picked={picked().includes(o.id) ? "" : undefined}
                  onClick={(e: MouseEvent) => keyClickTooSoon(card, e) || toggle(o.id)}
                  onKeyDown={(e: KeyboardEvent) => onOptionKey(e, i())}
                >
                  <span class="q__label">{o.label}</span>
                  <Show when={o.description}>
                    <span class="q__desc">{o.description}</span>
                  </Show>
                </Button>
              )}
            </For>
          </div>
          <Input size="sm" aria-label={t("chat.q.own")} placeholder={t("chat.q.own")} value={text()} onInput={(e) => setText(e.currentTarget.value)} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), submit())} />
        </div>
        <div class="perm__foot">
          <MoreBelow state={state} />
          <div class="perm__actions">
            <Button size="xl" variant="primary" disabled={!canSend()} onClick={(e: MouseEvent) => submit(e)}>
              {t("chat.q.send")}
            </Button>
          </div>
        </div>
      </section>
    </Show>
  );
}

/**
 * The run's task list: what is done, what it is at and what is left. `live`: the run is at work, so the current step spins (in a
 * run that stopped half-way it only stands out). Folded, the card is one line that still names the current step.
 */
export function PlanCard(props: { item: PlanCardItem; live?: boolean; state?: OpenState }) {
  const [own, setOwn] = createSignal<boolean>();
  const open = () => (props.state ? props.state.isOpen(props.item.key) : own()) ?? true;
  const toggle = (anchor: HTMLElement) => (props.state ? props.state.toggle(props.item.key, !open(), anchor) : setOwn(!open()));
  const total = () => props.item.items.length;
  const done = () => props.item.items.filter((i) => i.status === "done").length;
  const current = () => props.item.items.find((i) => i.status === "inProgress");
  return (
    <section class="plan" aria-label={t("chat.plan")} data-complete={done() === total() ? "" : undefined}>
      <button type="button" class="plan__head" aria-expanded={open()} onClick={(e) => toggle(e.currentTarget)}>
        <Icon icon={ListChecks} size={14} />
        <span class="plan__title">{t("chat.plan")}</span>
        <Show when={!open() && current()}>{(c) => <span class="plan__now ui-truncate">{c().active ?? c().content}</span>}</Show>
        <span class="plan__bar" aria-hidden="true">
          <i style={{ width: `${total() ? (done() / total()) * 100 : 0}%` }} />
        </span>
        <span class="plan__count ui-tnum">
          {done()}/{total()}
        </span>
        <span class="plan__chev" data-open={open() ? "" : undefined} aria-hidden="true">
          <Icon icon={ChevronRight} size={12} />
        </span>
      </button>
      <Show when={open()}>
        <ol class="plan__list">
          <For each={props.item.items}>
            {(i) => (
              <li class="plan__item" data-status={i.status} aria-current={i.status === "inProgress" ? "step" : undefined}>
                <span class="plan__mark" aria-hidden="true">
                  <Switch fallback={<Icon icon={CircleDashed} size={16} />}>
                    <Match when={i.status === "done"}>
                      <Icon icon={Check} size={12} />
                    </Match>
                    <Match when={i.status === "inProgress"}>
                      <Show when={props.live} fallback={<Icon icon={CircleEllipsis} size={16} />}>
                        <Spinner size={14} />
                      </Show>
                    </Match>
                  </Switch>
                </span>
                <span>{i.content}</span>
                <span class="ui-sr-only">{` (${t(i.status === "done" ? "chat.plan.done" : i.status === "inProgress" ? "chat.plan.inProgress" : "chat.plan.pending")})`}</span>
              </li>
            )}
          </For>
        </ol>
      </Show>
    </section>
  );
}

export function ThinkingBlock(props: { item: ThinkingItem }) {
  const [open, setOpen] = createSignal(false);
  const expanded = () => open() || !props.item.done;
  return (
    <div class="think" data-open={expanded() ? "" : undefined}>
      <button type="button" class="think__head" aria-expanded={expanded()} onClick={() => setOpen(!open())}>
        <span class="think__chev" data-open={expanded() ? "" : undefined}>
          <Icon icon={ChevronRight} size={12} />
        </span>
        <Icon icon={Brain} size={14} />
        <span>{props.item.done ? (thoughtSeconds(props.item) > 0 ? t("activity.thoughtFor", { n: thoughtSeconds(props.item) }) : t("chat.thought")) : t("chat.thinking")}</span>
      </button>
      <Show when={expanded()}>
        <p class="think__body ui-selectable">{props.item.text}</p>
      </Show>
    </div>
  );
}

/** The typed SDK errors of the sidecar (`sidecar/src/sdk.ts`), which start the message. */
const SDK_ERROR = /\bsdk_(missing|incompatible|unverified|broken): /;
const SdkInstall = lazy(() => import("../../modules/providers/SdkInstall").then((m) => ({ default: m.SdkInstall })));

export function ErrorCard(props: { item: ErrorItem; canRetry: boolean; onRetry: () => void }) {
  const run = useContext(TranscriptRun);
  const here = () => {
    const id = run();
    return id !== undefined && !agentRow(id)?.location;
  };
  const wording = () => errorWording(props.item.class, props.item.message);
  return (
    <div class="banner" data-tone="danger" role="alert">
      <Icon icon={CircleAlert} size={14} />
      <div class="banner__text">
        <div class="banner__title">{wording().title}</div>
        <div class="banner__hint ui-selectable">{wording().hint}</div>
        {/* the run could not start because of the SDK on this computer: the way out is right here, not in a terminal */}
        <Show when={SDK_ERROR.test(props.item.message) && here()}>
          <Suspense>
            <SdkInstall />
          </Suspense>
        </Show>
      </div>
      <Show when={props.canRetry && props.item.retryable}>
        <Button size="sm" variant="secondary" onClick={props.onRetry}>
          {t("chat.retry")}
        </Button>
      </Show>
    </div>
  );
}

const STOP_TEXT: Record<StopReason, MessageKey | undefined> = {
  endTurn: undefined,
  cancelled: "chat.stop.cancelled",
  maxTurns: "chat.stop.maxTurns",
  maxTokens: "chat.stop.maxTokens",
  refusal: "chat.stop.refusal",
  error: "chat.stop.error",
};

/** What the Continue button of the step-limit row sends: a plain new turn of the same run. */
export const CONTINUE_TEXT = "Continue";

export function TurnMarker(props: { item: TurnItem; /** The run is idle and this is its last row: Continue makes sense. */ canContinue?: boolean; onContinue?: () => void; /** What the turn came to: time, calls, changed files. */ work?: TurnWork; repoIds?: readonly string[] }) {
  /** A time of a second or more or a changed file is worth a line of its own; else the end of the turn is a plain rule. */
  const telling = () => (props.work && ((props.work.ms ?? 0) >= 1000 || props.work.files.length > 0) ? props.work : undefined);
  const stop = () => STOP_TEXT[props.item.stopReason];
  return (
    <Show when={props.item.stopReason === "maxTurns"} fallback={<Show when={telling()} fallback={<PlainTurnMarker item={props.item} />}>{(w) => <TurnSummary work={w()} repoIds={props.repoIds ?? []} stop={stop() ? t(stop()!) : undefined} />}</Show>}>
      <div class="banner" data-tone="warn" role="status" data-testid="step-limit">
        <Icon icon={CircleAlert} size={14} />
        <div class="banner__text">
          <div class="banner__title">{props.item.steps ? t("memory.stepLimit", { n: props.item.steps }) : t("memory.stepLimit.unknown")}</div>
        </div>
        <Show when={props.canContinue && props.onContinue}>
          <Button size="sm" variant="secondary" onClick={() => props.onContinue?.()}>
            {t("memory.stepLimit.continue")}
          </Button>
        </Show>
      </div>
      <Show when={telling()}>{(w) => <TurnSummary work={w()} repoIds={props.repoIds ?? []} />}</Show>
    </Show>
  );
}

function PlainTurnMarker(props: { item: TurnItem }) {
  return (
    <div class="turn-mark" role="status">
      <span class="turn-mark__rule" />
      <span>{STOP_TEXT[props.item.stopReason] ? t(STOP_TEXT[props.item.stopReason]!) : undefined}</span>
      <span class="turn-mark__rule" />
    </div>
  );
}
