// The runs list and the inbox the Loops window shows, kept fresh by the backend's `loops:changed` event. One subscription for the
// window; every reader is a signal.
import { createSignal } from "solid-js";
import { loopsApi } from "./api";
import type { InboxItem, RunRow } from "./types";

const [rows, setRows] = createSignal<RunRow[]>([]);
const [inbox, setInbox] = createSignal<InboxItem[]>([]);
export const runRows = rows;
export const loopsInbox = inbox;
/** How many questions of loops wait for the person (gates and script confirmations). */
export const loopsNeedYou = (): number => inbox().length;

export async function refreshRuns(): Promise<void> {
  try {
    const [r, i] = await Promise.all([loopsApi().runs(), loopsApi().inbox()]);
    setRows(r);
    setInbox(i);
  } catch {
    /* the list keeps what it had */
  }
}

let off: (() => void) | undefined;
/** Starts following the backend; returns the stop function. Safe to call twice. */
export function followRuns(): () => void {
  if (!off) {
    void refreshRuns();
    off = loopsApi().onChanged(() => void refreshRuns());
  }
  return () => {
    off?.();
    off = undefined;
  };
}
