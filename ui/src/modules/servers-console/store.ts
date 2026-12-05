// Health of the machines on screen. A card that is mounted says "visible" to the backend and polls; the backend decides whether a read happens
// (hidden, needs sign-in, host key changed, unreachable: never). The page only paces its own questions and stops while the window is hidden.
import { createSignal, onCleanup } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { ipc } from "../../ipc";
import type { HealthView } from "../../ipc/serversConsole";
import { boundedDelay } from "./logic";

const [health, setHealth] = createStore<Record<string, HealthView | undefined>>({});
const [ioError, setIoError] = createStore<Record<string, string | undefined>>({});

export const healthOf = (id: string): HealthView | undefined => health[id];
export const ioErrorOf = (id: string): string | undefined => ioError[id];

const messageOf = (e: unknown): string => (e as { message?: string } | null)?.message ?? String(e);

/** Users of a server's polling on this page (the machine card and the overview widget): the loop runs once per server. */
const users = new Map<string, number>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();
const inflight = new Set<string>();

const [windowVisible, setWindowVisible] = createSignal(typeof document === "undefined" ? true : !document.hidden);
if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => {
    setWindowVisible(!document.hidden);
    for (const id of users.keys()) {
      if (document.hidden) clear(id);
      else void step(id, false);
    }
  });
}
export { windowVisible };

function clear(id: string): void {
  const t = timers.get(id);
  if (t !== undefined) clearTimeout(t);
  timers.delete(id);
}

function apply(id: string, v: HealthView): void {
  setHealth(id, reconcile(v, { key: "tsMs" }));
  setIoError(id, undefined);
}

/** One poll step, then the next one is scheduled on the backend's pace. `force` is the person's Retry or Refresh. */
async function step(id: string, force: boolean): Promise<void> {
  if (!users.has(id) || inflight.has(id)) return;
  clear(id);
  inflight.add(id);
  let next: number | null = null;
  try {
    const v = await ipc.serversConsole.healthPoll(id, force);
    apply(id, v);
    next = v.stopped ? null : boundedDelay(v.nextInMs);
  } catch (e) {
    // the call itself failed (a jail, a removed server): say so, and ask again only after a long pause
    setIoError(id, messageOf(e));
    next = (e as { code?: string } | null)?.code === "jailed" ? null : 60_000;
  } finally {
    inflight.delete(id);
  }
  if (next !== null && users.has(id) && !document.hidden) timers.set(id, setTimeout(() => void step(id, false), next));
}

/** A card of this server is on screen until the returned function is called (or the owner is disposed). */
export function watchServer(id: string): () => void {
  const n = (users.get(id) ?? 0) + 1;
  users.set(id, n);
  let done = false;
  void ipc.serversConsole
    .healthVisible(id, true)
    .then((v) => {
      if (done) return;
      apply(id, v);
      if (n === 1 || !timers.has(id)) void step(id, false);
    })
    .catch((e) => setIoError(id, messageOf(e)));
  const stop = () => {
    if (done) return;
    done = true;
    const left = (users.get(id) ?? 1) - 1;
    if (left <= 0) {
      users.delete(id);
      clear(id);
    } else users.set(id, left);
    void ipc.serversConsole.healthVisible(id, false).catch(() => {});
  };
  try {
    onCleanup(stop);
  } catch {
    /* called outside an owner: the caller keeps `stop` */
  }
  return stop;
}

/** The person pressed Retry or Refresh: one read now, even after a stop. */
export function pollNow(id: string): Promise<void> {
  return step(id, true);
}

/** Tests: forget everything. */
export function resetConsoleStore(): void {
  for (const id of [...timers.keys()]) clear(id);
  users.clear();
  inflight.clear();
  for (const k of Object.keys(health)) setHealth(k, undefined);
  for (const k of Object.keys(ioError)) setIoError(k, undefined);
}
