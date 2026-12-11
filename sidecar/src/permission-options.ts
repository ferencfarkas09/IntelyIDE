// The buttons and the payload of a permission card, derived from the Rust verdict. Shared by the Claude gate and the mock adapter so the
// e2e flow through the mock exercises the same rules.
import { redact } from './redact.js';
import type { PermissionMode, PermissionOption, PolicyDecision } from './types.js';

/**
 * `allow_run` ("allow like this for this session") is offered only when Rust attached a `sessionAllow` offer to its Ask, or a card whose
 * `confirm` is not once-only; `allow_all` ("allow everything for this session", a second click in the window) on every card but a message to
 * another run and a secret card that is once-only (the run's folder is the home folder or above it: "everything" does not reach it). What a
 * yes allows is derived and kept by the host, never by the sidecar. ExitPlanMode never gets these (its card is built by `planPayload`).
 */
export function offeredOptions(d: Pick<PolicyDecision, 'sessionAllow' | 'confirm' | 'rule'>): PermissionOption[] {
  const secretOnce = d.confirm?.onceOnly === true && (d.confirm.kind === 'secretFile' || d.confirm.kind === 'secretEdit');
  // a card of the browser or the terminal: "everything for this run" only for the ordinary ones (an origin, the first terminal session); a
  // sensitive page, a script, an upload or a recording is once only (Rust says so with `onceOnly`, and the host refuses the rest too)
  const computerOnly = d.confirm?.kind === 'computer' && !(d.confirm.rule === 'chrome.origin' || d.confirm.rule === 'term.session');
  const all = d.rule?.startsWith('peer.') || secretOnce || computerOnly ? [] : (['allow_all'] as const);
  // a card of a refusal a person may lift: this one time, like this (not when Rust says only once), everything, or no
  if (d.confirm) return ['allow_once', ...(d.confirm.onceOnly ? [] : (['allow_run'] as const)), ...all, 'deny'];
  return ['allow_once', ...(d.sessionAllow ? (['allow_run'] as const) : []), ...all, 'deny'];
}

/** The working modes an ExitPlanMode approval may continue in (Bypass is never offered there, D2). */
export const PLAN_MODES: readonly PermissionMode[] = ['ask', 'edit', 'automatic'];
/** The plan text on the approval card: redacted, at most 64 KiB. */
export const PLAN_MAX_BYTES = 64 * 1024;

/** Cuts a string to at most `max` UTF-8 bytes without leaving half a character. */
export function cutBytes(text: string, max: number): { text: string; cut: boolean } {
  if (Buffer.byteLength(text) <= max) return { text, cut: false };
  return { text: Buffer.from(text).subarray(0, max).toString('utf8').replace(/�+$/, ''), cut: true };
}

/** `plan`, `planTruncated` and `modes` of an ExitPlanMode `permission.request`: the full text, redacted first and cut second. */
export function planPayload(raw: string): { plan: string; planTruncated?: true; modes: PermissionMode[] } {
  const { text, cut } = cutBytes(redact(raw), PLAN_MAX_BYTES);
  return { plan: text, ...(cut ? { planTruncated: true as const } : {}), modes: [...PLAN_MODES] };
}
