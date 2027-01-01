// The extras toggle `computer.use` (Settings > Computer use). DEFAULT OFF, unlike most extras: nothing about the browser or the terminal is
// offered until the person turns it on. The flag is mirrored in localStorage so the New run dialog can read it synchronously;
// settings.json (namespace "extras", key "computer.use") is the durable copy, and it is what the Rust host reads at every decision.
import { createSignal } from "solid-js";
import { ipc } from "../../ipc";

const KEY = "intely.extra.computer.use";
const EXTRA = "computer.use";
const HOSTS = "computer.sensitive";

const read = (): boolean => {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
};

const [on, setOn] = createSignal(read());
const [hosts, setHosts] = createSignal<string[]>([]);
/** Set once the person flips the switch: a slower read of settings.json must not undo that. */
let chosen = false;
export const computerEnabled = on;
/** The hosts the person added to the sensitive list (the built-in list is code and cannot be changed here). */
export const sensitiveHosts = hosts;

export function setComputerEnabled(next: boolean): void {
  chosen = true;
  setOn(next);
  try {
    localStorage.setItem(KEY, next ? "1" : "0");
  } catch {
    /* private window: the toggle still works for this run */
  }
  void ipc.settings.set("extras", { [EXTRA]: next }).catch(() => {});
}

/** A host name as the list stores it: lower case, no scheme, path, port or leading `*.`; `undefined` when it is not one. */
export function normalizeHost(raw: string): string | undefined {
  const h = raw.trim().toLowerCase().replace(/^[a-z][a-z0-9+.-]*:\/\//, "").replace(/^\*\./, "").split(/[/?#:]/)[0] ?? "";
  return /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9-]{2,}$/.test(h) ? h : undefined;
}

export function addSensitiveHost(raw: string): boolean {
  const h = normalizeHost(raw);
  if (!h) return false;
  if (hosts().includes(h)) return true;
  const next = [...hosts(), h].slice(0, 200);
  setHosts(next);
  void ipc.settings.set("extras", { [HOSTS]: next }).catch(() => {});
  return true;
}

export function removeSensitiveHost(h: string): void {
  const next = hosts().filter((x) => x !== h);
  setHosts(next);
  void ipc.settings.set("extras", { [HOSTS]: next }).catch(() => {});
}

/** Adopts the durable values when the mirror was empty or stale. Never throws. */
export async function syncComputer(): Promise<void> {
  try {
    const extras = await ipc.settings.get("extras");
    const v = extras[EXTRA];
    if (!chosen && typeof v === "boolean" && v !== on()) {
      setOn(v);
      try {
        localStorage.setItem(KEY, v ? "1" : "0");
      } catch {
        /* ignore */
      }
    }
    const h = extras[HOSTS];
    if (Array.isArray(h)) setHosts(h.filter((x): x is string => typeof x === "string"));
  } catch {
    /* settings unavailable: keep the mirror */
  }
}
