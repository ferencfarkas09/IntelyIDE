import type { ServerState, ServerView } from "../../ipc/servers";
import { statusChip, type ChipTone } from "./logic";

/** The steps of the wizard, in order. `working` is the install and verify run; `done` is the last. */
export type WizardStep = "address" | "hostkey" | "credentials" | "working" | "done";
export const STEP_ORDER: WizardStep[] = ["address", "hostkey", "credentials", "working", "done"];

export interface AddressValues {
  name: string;
  host: string;
  user: string;
  /** Text, so an empty field can be told apart from a bad one. */
  port: string;
}
export type AddressField = keyof AddressValues;
export type AddressErrorKey = "srvWiz.err.name" | "srvWiz.err.host" | "srvWiz.err.user" | "srvWiz.err.port";

export const emptyAddress = (): AddressValues => ({ name: "", host: "", user: "", port: "22" });

/** `[A-Za-z0-9._-]`, 1 to 253 chars, never a leading `-` or `..`: the same rule the backend applies before anything reaches ssh. */
export const hostOk = (h: string): boolean => h.length > 0 && h.length <= 253 && !h.startsWith("-") && !h.includes("..") && /^[A-Za-z0-9._-]+$/.test(h);
export const userOk = (u: string): boolean => u.length > 0 && u.length <= 64 && !u.startsWith("-") && !u.includes("..") && /^[A-Za-z0-9._-]+$/.test(u);
export const parsePort = (p: string): number | undefined => {
  const t = p.trim();
  if (!/^\d{1,5}$/.test(t)) return undefined;
  const n = Number(t);
  return n >= 1 && n <= 65535 ? n : undefined;
};

export function validateAddress(v: AddressValues): Partial<Record<AddressField, AddressErrorKey>> {
  const e: Partial<Record<AddressField, AddressErrorKey>> = {};
  if (!v.name.trim() || v.name.trim().length > 60) e.name = "srvWiz.err.name";
  if (!hostOk(v.host.trim())) e.host = "srvWiz.err.host";
  if (!userOk(v.user.trim())) e.user = "srvWiz.err.user";
  if (parsePort(v.port) === undefined) e.port = "srvWiz.err.port";
  return e;
}

/** `user@host`: what ssh gets. The port is always saved explicitly, 22 included, so the host key that was scanned is the one that is checked. */
export const destinationOf = (v: AddressValues): string => `${v.user.trim()}@${v.host.trim()}`;

/** The destination of a saved server split back into user and host (an ssh_config alias has no user). */
export function splitDestination(destination: string): { user?: string; host: string } {
  const i = destination.lastIndexOf("@");
  return i < 0 ? { host: destination } : { user: destination.slice(0, i), host: destination.slice(i + 1) };
}

/** `SHA256:abcdefgh...uvwxyz`: the head and the tail are what a person compares; the full value is in the title and in the copy. */
export function shortFingerprint(fp: string, head = 14, tail = 6): string {
  return fp.length <= head + tail + 1 ? fp : `${fp.slice(0, head)}…${fp.slice(-tail)}`;
}

/** Makes sure a text never carries the secret that was sent (a defence on top of the backend's masking). */
export function scrub(text: string, secret: string): string {
  return secret.length >= 1 && text.includes(secret) ? text.split(secret).join("***") : text;
}

export type CardChipId = "ready" | "needsSetup" | "unreachable" | "unchecked" | "needsSignIn" | "hostKeyChanged";

/** The one chip of a card: a sign-in or host key problem outranks what the last check found. */
export function cardChip(v: Pick<ServerView, "state" | "status">): { id: CardChipId; tone: ChipTone } {
  if (v.state === "needsSignIn") return { id: "needsSignIn", tone: "warn" };
  if (v.state === "hostKeyChanged") return { id: "hostKeyChanged", tone: "danger" };
  return statusChip(v.status);
}

/** What the recovery row of a card offers for a state; `connected` and `unknown` have none. */
export function recoveryOf(state: ServerState, reachable: boolean | undefined): "signIn" | "review" | "testAgain" | undefined {
  if (state === "needsSignIn") return "signIn";
  if (state === "hostKeyChanged") return "review";
  if (state === "unreachable" || (state === "unknown" && reachable === false)) return "testAgain";
  return undefined;
}
