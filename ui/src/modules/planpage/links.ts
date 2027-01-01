// What a link in a plan may do. The sanitised markdown has no <a>; the page makes a button and asks this function. Only the
// host of the URL decides, never the text of the link.
export type LinkVerdict =
  | { kind: "inert"; reason: "scheme" | "userinfo" | "invalid" | "http" | "chars" }
  /** A loopback address: opened in the system browser without a question (the host validates it again). */
  | { kind: "loopback"; url: string }
  /** Any other https host: shown in full in a confirm dialog first. */
  | { kind: "confirm"; url: string; host: string };

const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]"]);
const MAX_URL = 2048;
// controls, bidi overrides and isolates, zero-width characters, the BOM: a link carrying one is never opened
const HIDDEN = /[\u0000-\u0020\u007f-\u009f\u00ad\u200b-\u200f\u2028\u2029\u202a-\u202e\u2060-\u206f\ufeff]/u;

export function classifyLink(href: string): LinkVerdict {
  if (href.length > MAX_URL) return { kind: "inert", reason: "invalid" };
  if (HIDDEN.test(href)) return { kind: "inert", reason: "chars" };
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return { kind: "inert", reason: "invalid" };
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return { kind: "inert", reason: "scheme" };
  if (url.username || url.password) return { kind: "inert", reason: "userinfo" };
  if (LOOPBACK.has(url.hostname.toLowerCase())) return { kind: "loopback", url: url.href };
  // the host of the system browser only opens https for anything that is not on this machine
  if (url.protocol === "http:") return { kind: "inert", reason: "http" };
  return { kind: "confirm", url: url.href, host: url.hostname };
}
