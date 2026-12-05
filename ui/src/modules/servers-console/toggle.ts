// The Settings toggle of this extra (extras key `servers.console`). It starts switched OFF: the console reads the machines it shows over ssh
// (a bounded, read-only look every 30 s while a card is on screen), so the person opts in. The flag is mirrored in localStorage so
// `register()` can read it synchronously (no IPC at startup); settings.json (namespace "extras") is the durable copy.
import { createSignal } from "solid-js";
import { ipc } from "../../ipc";
import { readStored, writeStored } from "../../ui-kit/storage";

const KEY = "intely.extra.servers.console";
export const EXTRAS_KEY = "servers.console";

const [on, setOn] = createSignal(readStored(KEY) === "1");
/** Set once the user flips the switch: a slower read of settings.json must not undo that. */
let chosen = false;
export const serversConsoleEnabled = on;

export function setServersConsoleEnabled(next: boolean): void {
  chosen = true;
  setOn(next);
  writeStored(KEY, next ? "1" : "0");
  void ipc.settings.set("extras", { [EXTRAS_KEY]: next }).catch(() => {});
}

/** Adopts the durable value when the mirror was empty or stale. Never throws. */
export async function syncServersConsoleEnabled(): Promise<void> {
  try {
    const v = (await ipc.settings.get("extras"))[EXTRAS_KEY];
    if (!chosen && typeof v === "boolean" && v !== on()) {
      setOn(v);
      writeStored(KEY, v ? "1" : "0");
    }
  } catch {
    /* settings unavailable: keep the mirror */
  }
}
