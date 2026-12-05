// Screenshots and layout checks of the 1.15 refresh against the MOCK UI in headless Chromium (no app binary, no WKWebView):
// the Agent run with a permission request, a question, a plan to approve, two requests at once, a request with a 200-character
// path and one with a long command, a finished and a throttled run, the Dashboard, the New run dialog and the editor (a file
// opened from the Project tree, a secret file after Reveal: its text must be on screen) in Standard and Glass,
// light and dark, at 1440x900, 1100x700 and 960x600, and two stacked panes at 1440x900. The busy views are a long unattended
// run (Compact tool activity, the same run in the Detailed view, the run while a command works, and the groups opened and folded
// again, where the pressed toggle must not move and nothing may scroll sideways).
// Every shot is audited in the page: text contrast below 4.5:1 (3:1 for large text, badges included), controls that are covered
// or off screen, a focused control that is not fully on screen, a request card whose title, target line or buttons are not
// fully inside the visible part of the transcript, a transcript whose VISIBLE scroll area (the scroller minus whatever lies over
// it) is shorter than 200 px, header chips or a page that scroll sideways. The two-request view also plays the keyboard
// sequence: Enter on the focused "Allow once", then the other card must be fully on screen with the focus, unanswered by an
// Enter that came straight after. What it cannot tell: how WKWebView (the Mac web view) paints; that needs scripts/shots.sh.
//
//   VITE_MOCK_IPC=1 pnpm --dir ui exec vite build --outDir ../.scratch/mock-ui      (or: pnpm --dir ui dev)
//   node scripts/e2e/ui-refresh-shots.mjs [--dir .scratch/mock-ui | --base http://localhost:1420] [--out .scratch/refresh-shots]
//                                         [--locale hu] [--scale 2] [--only agent-run,question,plan,two-requests,context-meter,plan-usage,...]
//                                         [--skins standard,glass] [--themes dark,light] [--sizes 960x600,1440x900]
// Playwright comes from PW_DIR (a folder with playwright-core, default .scratch/pw) or from a global install.
import { createRequire } from "node:module";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};

function loadChromium() {
  for (const from of [path.resolve(process.env.PW_DIR || ".scratch/pw") + "/package.json", import.meta.url]) {
    for (const name of ["playwright-core", "playwright"]) {
      try {
        return createRequire(from)(name).chromium;
      } catch {
        /* try the next place */
      }
    }
  }
  throw new Error("Playwright not found: set PW_DIR to a folder that has playwright-core, or install playwright globally");
}

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".woff2": "font/woff2", ".json": "application/json", ".wasm": "application/wasm" };

/** Serves a built mock bundle from a folder; resolves to its base URL and a close function. */
function serve(dir) {
  const root = path.resolve(dir);
  const server = http.createServer((req, res) => {
    let p = decodeURIComponent(new URL(req.url, "http://x").pathname);
    if (p.endsWith("/")) p += "index.html";
    const file = path.join(root, p);
    if (!file.startsWith(root) || !fs.existsSync(file)) {
      res.writeHead(404);
      return res.end();
    }
    res.writeHead(200, { "content-type": TYPES[path.extname(file)] || "application/octet-stream" });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve({ base: `http://127.0.0.1:${server.address().port}`, close: () => server.close() })));
}

/**
 * Runs in the page; returns { low, covered, hscroll }. Backgrounds are alpha-composited up the ancestors (Glass tints end on
 * the base colour of the backdrop). The chosen item of a segmented control is skipped: its fill is a sibling (the thumb), and
 * accents.test.ts holds the on-accent ink to 4.5:1.
 */
function audit(opts = {}) {
  const minRoom = opts.minRoom ?? 200;
  const parse = (c) => { const m = /rgba?\(\s*([\d.]+)[ ,]+([\d.]+)[ ,]+([\d.]+)(?:[ ,/]+([\d.]+))?/.exec(c || ""); return m ? { r: +m[1], g: +m[2], b: +m[3], a: m[4] === undefined ? 1 : +m[4] } : null; };
  const lum = ({ r, g, b }) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const ratio = (a, b) => { const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x); return (hi + 0.05) / (lo + 0.05); };
  const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
  const base = () => { const dark = document.documentElement.getAttribute("data-theme") !== "light"; const glass = document.documentElement.getAttribute("data-skin") === "glass"; return glass ? (dark ? { r: 13, g: 16, b: 34, a: 1 } : { r: 238, g: 240, b: 251, a: 1 }) : parse(getComputedStyle(document.body).backgroundColor) ?? { r: 255, g: 255, b: 255, a: 1 }; };
  const bgOf = (el) => { const layers = []; for (let n = el; n && n.nodeType === 1; n = n.parentElement) { const c = parse(getComputedStyle(n).backgroundColor); if (c && c.a > 0) { layers.push(c); if (c.a >= 1) break; } } let bg = layers.length && layers[layers.length - 1].a >= 1 ? layers.pop() : base(); for (const l of layers.reverse()) bg = over(l, bg); return bg; };
  const visible = (el) => { const r = el.getBoundingClientRect(); const cs = getComputedStyle(el); return r.width > 1 && r.height > 1 && cs.visibility !== "hidden" && cs.display !== "none" && +cs.opacity > 0.05 && r.bottom > 0 && r.right > 0 && r.top < innerHeight && r.left < innerWidth; };
  const hiddenUp = (el) => { for (let n = el; n && n.nodeType === 1; n = n.parentElement) { const cs = getComputedStyle(n); if (cs.visibility === "hidden" || +cs.opacity < 0.05 || n.hasAttribute("inert")) return true; } return false; };
  // A modal dialog covers the window on purpose: with one open, only what is inside it is checked.
  // (the second step of a confirm card is an alertdialog inside the card, not a modal: it covers nothing)
  const modal = [...document.querySelectorAll('[role="dialog"], [role="alertdialog"]')].filter((el) => visible(el) && !el.closest("section.perm")).pop();
  const inScope = (el) => !modal || modal.contains(el);
  const low = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  const seen = new Set();
  for (let t = walker.nextNode(); t; t = walker.nextNode()) {
    const el = t.parentElement; if (!el || seen.has(el) || !t.nodeValue.trim()) continue; seen.add(el);
    if (!visible(el) || hiddenUp(el) || !inScope(el)) continue;
    if (el.closest("[disabled], [aria-disabled='true'], .ui-sr-only, .cm-editor, .xterm, .dpv__sign, .ui-kbd, .pmark, .ui-seg__item[aria-checked='true']")) continue;
    const cs = getComputedStyle(el); const fg0 = parse(cs.color); if (!fg0) continue;
    const bg = bgOf(el); const fg = over(fg0, bg); const r = ratio(fg, bg);
    const big = parseFloat(cs.fontSize) >= 18.66 || (parseFloat(cs.fontSize) >= 14 && +cs.fontWeight >= 700);
    if (r < (big ? 3 : 4.5)) low.push(`${r.toFixed(2)} ${el.className && typeof el.className === "string" ? "." + el.className.split(" ")[0] : el.tagName} "${t.nodeValue.trim().slice(0, 28)}"`);
  }
  const covered = [];
  for (const el of document.querySelectorAll("button, a[href], input, textarea, select, [role='radio'], [role='tab']")) {
    if (!visible(el) || hiddenUp(el) || !inScope(el)) continue;
    const r = el.getBoundingClientRect();
    if (r.right > innerWidth + 1 || r.bottom > innerHeight + 1 || r.left < -1 || r.top < -1) {
      // off-screen is fine inside a scroller; report only when no ancestor scrolls
      let scrolls = false; for (let n = el.parentElement; n; n = n.parentElement) { const cs = getComputedStyle(n); if (/(auto|scroll)/.test(cs.overflowY + cs.overflowX)) { scrolls = true; break; } }
      if (!scrolls) covered.push(`offscreen ${el.getAttribute("aria-label") ?? el.textContent.trim().slice(0, 24)}`);
      continue;
    }
    const cx = r.left + r.width / 2, cy = r.top + r.height / 2; const top = document.elementFromPoint(cx, cy);
    if (top && !el.contains(top) && !top.contains(el) && !top.closest(".ui-toast, .ui-toaster, .ui-tooltip")) {
      const label = el.getAttribute("aria-label") ?? el.textContent.trim().slice(0, 24);
      // clipped by its own scroller (centre scrolled out of view) is not an overlap
      let clipped = false; for (let n = el.parentElement; n; n = n.parentElement) { const cs = getComputedStyle(n); if (/(auto|scroll|hidden)/.test(cs.overflowY + cs.overflowX)) { const pr = n.getBoundingClientRect(); if (cy < pr.top || cy > pr.bottom || cx < pr.left || cx > pr.right) { clipped = true; break; } } }
      if (!clipped) covered.push(`covered "${label}" by ${top.className && typeof top.className === "string" ? "." + top.className.split(" ")[0] : top.tagName}`);
    }
  }
  // What has the keyboard focus must be on screen: inside the window and inside every scroller or clip around it. A focused
  // "Allow once" under the run header would be pressed by Enter without having been seen.
  const focus = [];
  const active = document.activeElement;
  if (active && active !== document.body && inScope(active)) {
    const r = active.getBoundingClientRect();
    let box = { top: 0, left: 0, bottom: innerHeight, right: innerWidth };
    for (let n = active.parentElement; n; n = n.parentElement) {
      const cs = getComputedStyle(n);
      if (!/(auto|scroll|hidden|clip)/.test(cs.overflowY + cs.overflowX)) continue;
      const pr = n.getBoundingClientRect();
      box = { top: Math.max(box.top, pr.top), left: Math.max(box.left, pr.left), bottom: Math.min(box.bottom, pr.bottom), right: Math.min(box.right, pr.right) };
    }
    if (r.top < box.top - 1 || r.bottom > box.bottom + 1 || r.left < box.left - 1 || r.right > box.right + 1) {
      focus.push(`the focused control "${(active.getAttribute("aria-label") ?? active.textContent ?? "").trim().slice(0, 30)}" is not fully on screen (${Math.round(r.top)}-${Math.round(r.bottom)} in ${Math.round(box.top)}-${Math.round(box.bottom)})`);
    }
  }
  // The visible rectangle of a scroller: its client box, cut by the window.
  const viewOf = (scroller) => { const r = scroller.getBoundingClientRect(); const top = r.top + scroller.clientTop; return { top: Math.max(0, top), bottom: Math.min(innerHeight, top + scroller.clientHeight), left: Math.max(0, r.left + scroller.clientLeft), right: Math.min(innerWidth, r.left + scroller.clientLeft + scroller.clientWidth) }; };
  const inside = (el, box) => { const r = el.getBoundingClientRect(); return r.height > 0 && r.top >= box.top - 1 && r.bottom <= box.bottom + 1 && r.left >= box.left - 1 && r.right <= box.right + 1; };
  const span = (el) => { const r = el.getBoundingClientRect(); return `${Math.round(r.top)}-${Math.round(r.bottom)}`; };
  // The conversation must keep a usable height in the smallest window: what counts is the part of the scroller that can be
  // seen, so whatever lies over it (the cards above the transcript, the typing line, a banner, the jump button) is taken off.
  // Sampled row by row at two x positions; the longest run of rows that show the scroller's own content is the visible area.
  const room = [];
  const sizes = [];
  const transient = ".ui-toast, .ui-toaster, .ui-tooltip";
  const scrollers = modal ? [] : [...document.querySelectorAll('[data-testid="transcript"] .ui-scroll__viewport')].filter(visible);
  for (const scroller of scrollers) {
    const box = viewOf(scroller);
    const xs = [box.left + (box.right - box.left) * 0.3, box.left + (box.right - box.left) * 0.6];
    let best = 0, run = 0;
    for (let y = Math.ceil(box.top); y < Math.floor(box.bottom); y++) {
      const free = xs.every((x) => { const top = document.elementsFromPoint(x, y + 0.5).find((el) => !el.closest(transient)); return !!top && scroller.contains(top); });
      run = free ? run + 1 : 0;
      best = Math.max(best, run);
    }
    const chat = scroller.closest(".chat");
    const h = (sel) => { const el = chat?.querySelector(sel); return el ? Math.round(el.getBoundingClientRect().height) : 0; };
    sizes.push({ header: h(".run-header"), composer: h(".composer"), transcript: best });
    if (best < minRoom) room.push(`the visible transcript is ${best} px tall (minimum ${minRoom}; the scroller is ${Math.round(box.bottom - box.top)} px, header ${h(".run-header")}, composer ${h(".composer")})`);
  }
  const chips = modal ? null : document.querySelector(".run-header__chips");
  if (chips && chips.scrollWidth > chips.clientWidth + 1 && getComputedStyle(chips).display !== "contents") room.push("the header chips scroll sideways");
  // Request cards (permission, question, plan). In each transcript one card is the one to answer: the one with the focus, else
  // the one that shows most of itself. Its title, its target line and every button of its action row must be fully inside the
  // visible rectangle of the scroller and inside the card (a card that scrolls as a whole hides its own top or foot), and no
  // button may have the focus unless it is fully visible there.
  const cards = [];
  for (const scroller of scrollers) {
    const box = viewOf(scroller);
    const open = [...scroller.querySelectorAll("section.perm")];
    if (!open.length) continue;
    const shown = (c) => { const r = c.getBoundingClientRect(); return Math.max(0, Math.min(r.bottom, box.bottom) - Math.max(r.top, box.top)); };
    const current = open.find((c) => c.contains(active)) ?? open.slice().sort((a, b) => shown(b) - shown(a))[0];
    // a button that sticks out of the side of the card (a label too long for its width) counts as not visible too
    const cardBox = (() => { const r = current.getBoundingClientRect(); return { top: Math.max(r.top, box.top), bottom: Math.min(r.bottom, box.bottom), left: Math.max(r.left, box.left), right: Math.min(r.right, box.right) }; })();
    const name = (current.getAttribute("aria-label") ?? "request").slice(0, 30);
    const parts = [["title", current.querySelector(".perm__title")], ...(current.matches(".plan-approval") ? [] : [["target line", current.querySelector(".perm__target")]]), ...[...current.querySelectorAll(".perm__foot .perm__actions button")].map((b) => [`button "${b.textContent.trim().slice(0, 24)}"`, b])];
    if (parts.length < 2) cards.push(`${name}: no action button found`);
    // the layout that keeps the top and the actions on screen: a height cap and a middle that scrolls inside the card
    if (getComputedStyle(current).maxHeight === "none") cards.push(`${name}: the card has no max-height (it can be taller than the transcript)`);
    const middle = current.querySelector(":scope > .perm__body");
    if (!middle) cards.push(`${name}: the card has no scrolling middle (.perm__body)`);
    else if (!/(auto|scroll)/.test(getComputedStyle(middle).overflowY)) cards.push(`${name}: the card's middle does not scroll (overflow-y ${getComputedStyle(middle).overflowY})`);
    if (!inside(current, box)) cards.push(`${name}: the card is not fully inside the transcript's visible area (${span(current)} in ${Math.round(box.top)}-${Math.round(box.bottom)})`);
    for (const [what, el] of parts) {
      if (!el) cards.push(`${name}: no ${what}`);
      else if (!inside(el, cardBox)) cards.push(`${name}: the ${what} is not fully visible (${span(el)} in ${Math.round(cardBox.top)}-${Math.round(cardBox.bottom)})`);
    }
    for (const c of open) {
      // a confirm card never has the focus on a choice that allows more than this one call
      if (c.contains(active) && active.matches('[data-testid="stop-run"], [data-testid="stop-confirm-yes"], [data-testid="perm-all"]')) cards.push(`${name}: the focus is on "${active.textContent.trim().slice(0, 30)}", a run-wide choice`);
      if (c.contains(active) && active.matches("button, [role='radio']")) {
        const r = c.getBoundingClientRect();
        let clip = { top: Math.max(r.top, box.top), bottom: Math.min(r.bottom, box.bottom), left: box.left, right: box.right };
        const body = active.closest(".perm__body");
        if (body) { const b = body.getBoundingClientRect(); clip = { ...clip, top: Math.max(clip.top, b.top), bottom: Math.min(clip.bottom, b.bottom) }; }
        if (!inside(active, clip)) cards.push(`${name}: the focus is on "${active.textContent.trim().slice(0, 24)}", which is not fully visible (${span(active)} in ${Math.round(clip.top)}-${Math.round(clip.bottom)})`);
      }
    }
  }
  return { low: [...new Set(low)].slice(0, 25), covered: [...new Set([...covered, ...focus, ...room, ...cards])].slice(0, 25), hscroll: document.documentElement.scrollWidth > innerWidth, sizes };
}

/**
 * Runs in the page from its first script on: watches the keyboard focus on every animation frame and right after every
 * `focus()` call, and records each moment a control has the focus while it is not fully on screen (outside the window or any
 * scroller or clip around it), or while it sits in a request card whose top block or row of actions is not fully inside the
 * transcript's visible area. The audit fails on any such moment, not only on the state at the end (a focus that is moved
 * before the card is revealed and checked lasts a few frames and is gone by the time of the shot).
 */
function focusWatch() {
  const bad = (window.__focusBad = []);
  const clipBox = (el) => {
    let box = { top: 0, left: 0, bottom: innerHeight, right: innerWidth };
    for (let n = el.parentElement; n; n = n.parentElement) {
      const cs = getComputedStyle(n);
      if (!/(auto|scroll|hidden|clip)/.test(cs.overflowY + cs.overflowX)) continue;
      const r = n.getBoundingClientRect();
      box = { top: Math.max(box.top, r.top), left: Math.max(box.left, r.left), bottom: Math.min(box.bottom, r.bottom), right: Math.min(box.right, r.right) };
    }
    return box;
  };
  const inside = (r, b) => r.height > 0 && r.top >= b.top - 1 && r.bottom <= b.bottom + 1 && r.left >= b.left - 1 && r.right <= b.right + 1;
  const check = (how) => {
    const a = document.activeElement;
    if (!a || a === document.body || !a.matches?.("button, a[href], [role='radio'], [role='button'], [role='tab'], [role='menuitem']")) return;
    const label = (a.getAttribute("aria-label") ?? a.textContent ?? "").trim().slice(0, 30);
    let why = "";
    if (!inside(a.getBoundingClientRect(), clipBox(a))) why = "the control is not fully on screen";
    const card = a.closest("section.perm");
    if (!why && card) {
      const scroller = card.closest(".ui-scroll__viewport");
      const view = scroller ? clipBox(card) : { top: 0, left: 0, bottom: innerHeight, right: innerWidth };
      for (const part of [card.querySelector(".perm__top"), card.querySelector(".perm__foot")]) {
        if (!part || !inside(part.getBoundingClientRect(), view)) why = "its card's top or actions are not fully on screen";
      }
    }
    if (why && !bad.some((b) => b.label === label && b.why === why)) bad.push({ label, why, how, at: Math.round(performance.now()) });
  };
  const original = HTMLElement.prototype.focus;
  HTMLElement.prototype.focus = function (...args) {
    const out = original.apply(this, args);
    check("focus()");
    return out;
  };
  const frame = () => {
    check("frame");
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
}

/** Where the keyboard focus is among the open request cards of the page: the card's index and whether it is on its first-choice button. */
const focusState = (page) => page.evaluate(() => {
  const open = [...document.querySelectorAll("section.perm")];
  const a = document.activeElement;
  return { open: open.length, card: open.findIndex((c) => c.contains(a)), primary: !!a?.hasAttribute?.("data-primary"), label: (a?.textContent ?? "").trim().slice(0, 30) };
});

/**
 * Two requests wait. Enter on the focused "Allow once" (after the 600 ms key guard) answers the first; the second must then be
 * fully visible and hold the focus, and neither an Enter pressed straight after the first nor one pressed just after the focus
 * moved may have answered it. A last Enter, after the guard, answers it: the keyboard still works.
 */
async function twoRequestSequence(page, { name, out, minRoom }) {
  const findings = [];
  const start = await focusState(page);
  if (start.open !== 2) return [`sequence: expected 2 open requests, found ${start.open}`];
  if (start.card !== 0 || !start.primary) findings.push(`sequence: the focus is not on the first request's first choice (card ${start.card}, "${start.label}")`);
  await page.waitForTimeout(700);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter"); // already on its way when the first card went away
  await page.waitForTimeout(300);
  await page.keyboard.press("Enter"); // the focus has just arrived on the other card: still guarded
  await page.waitForTimeout(700);
  const after = await focusState(page);
  if (after.open !== 1) findings.push(`sequence: ${after.open} request(s) open after one Enter and two early ones (expected 1: the second must not be answered unseen)`);
  else if (after.card !== 0 || !after.primary) findings.push(`sequence: the second request does not hold the focus on its first choice (focus on "${after.label}")`);
  await page.screenshot({ path: path.join(out, `${name}-after-enter.png`) });
  const a = await page.evaluate(audit, { minRoom });
  findings.push(...a.covered.map((f) => `after Enter: ${f}`));
  await page.keyboard.press("Enter");
  await page.waitForTimeout(600);
  const end = await focusState(page);
  if (end.open !== 0) findings.push(`sequence: ${end.open} request(s) still open after Enter on the second one, past the guard`);
  return findings;
}

/**
 * The typing guard: the person types a message while a request arrives. The composer must keep the focus and every character
 * (a space typed after the card appeared must not press one of its buttons), and the request must still be open.
 */
async function typingSequence(page, { name, out }) {
  const findings = [];
  const field = page.locator('[data-testid="composer"] textarea').first();
  await field.click();
  const text = "Please keep the currency symbol after the amount for forint, and check the totals row of the list ";
  let typed = "";
  for (const ch of text) {
    await page.keyboard.type(ch);
    typed += ch;
    await page.waitForTimeout(25);
  }
  if (await page.locator("section.perm").count()) findings.push("typing: the request arrived before the draft was typed (the scenario is too fast for this machine)");
  // keep typing spaces (the key that presses a focused button) until the request is there, and some more after it
  for (let i = 0; i < 400 && !(await page.locator("section.perm").count()); i++) {
    await page.keyboard.type(" ");
    typed += " ";
    await page.waitForTimeout(25);
  }
  for (let i = 0; i < 20; i++) {
    await page.keyboard.type(" ");
    typed += " ";
    await page.waitForTimeout(40);
  }
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(out, `${name}-typed.png`) });
  const state = await page.evaluate(() => ({ open: document.querySelectorAll("section.perm").length, focus: document.activeElement?.tagName, inComposer: !!document.activeElement?.closest('[data-testid="composer"]'), value: document.querySelector('[data-testid="composer"] textarea')?.value ?? "" }));
  if (state.open !== 1) findings.push(`typing: ${state.open} open request(s) after typing (expected 1: a space typed into the draft answered it)`);
  if (!state.inComposer) findings.push(`typing: the focus left the composer (it is on ${state.focus})`);
  if (state.value !== typed) findings.push(`typing: the draft lost characters (${state.value.length} of ${typed.length})`);
  return findings;
}

/**
 * Review 3's blocker: the person clicks into the EMPTY composer, a request arrives, and they start typing a moment later. No key
 * may answer the card: it stays open and the composer gets every character.
 */
async function emptyComposerSequence(page, { name, out }) {
  const findings = [];
  const text = "go ahead and fix it";
  await page.locator("section.perm").first().waitFor({ timeout: 20000 });
  await page.waitForTimeout(1500);
  for (const ch of text) {
    await page.keyboard.type(ch);
    await page.waitForTimeout(60 + Math.round(Math.random() * 90));
  }
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(out, `${name}-typed.png`) });
  const state = await page.evaluate(() => ({
    open: document.querySelectorAll("section.perm").length,
    resolved: document.querySelectorAll(".perm--done").length,
    inComposer: !!document.activeElement?.closest('[data-testid="composer"]'),
    focus: (document.activeElement?.textContent ?? document.activeElement?.tagName ?? "").trim().slice(0, 30),
    value: document.querySelector('[data-testid="composer"] textarea')?.value ?? "",
  }));
  if (state.open !== 1 || state.resolved) findings.push(`empty composer: the request was answered by typing (${state.open} open, ${state.resolved} resolved)`);
  if (!state.inComposer) findings.push(`empty composer: the focus left the composer (it is on "${state.focus}")`);
  if (state.value !== text) findings.push(`empty composer: the composer has "${state.value}", expected "${text}"`);
  return findings;
}

/** Every control of the New run dialog has a usable width (the effort picker was 0 px wide in the one-column layout). */
async function newRunWidths(page) {
  return page.evaluate(() => {
    const dialog = document.querySelector('[role="dialog"]');
    if (!dialog) return ["new run: no dialog"];
    const out = [];
    const label = (el) => (el.getAttribute("aria-label") ?? el.textContent ?? el.tagName).trim().slice(0, 30);
    for (const el of dialog.querySelectorAll("button, input, textarea, select, [role='radio'], [role='switch'], [role='radiogroup'], [role='combobox']")) {
      const cs = getComputedStyle(el);
      if (cs.display === "none" || cs.visibility === "hidden" || el.closest("[hidden], .ui-sr-only")) continue;
      const r = el.getBoundingClientRect();
      if (el.type === "checkbox" || el.type === "radio" || el.type === "file") continue;
      const min = el.matches("[role='radiogroup']") ? 120 : el.matches("input, textarea, select") ? 60 : 20;
      if (r.width < min) out.push(`new run: "${label(el)}" is ${Math.round(r.width)} px wide (minimum ${min})`);
      if (r.right > dialog.getBoundingClientRect().right + 1) out.push(`new run: "${label(el)}" sticks out of the dialog`);
    }
    return out;
  });
}

/** The run-wide choice of a secret card asks a second time: the question is shown and the focus is on Cancel, never on Yes. */
async function stopSecondStep(page) {
  await page.waitForTimeout(700); // past the key guard of the new card
  // the toast of the new request is closed first (closing it later would move the focus that is checked here)
  for (const close of await page.locator(".ui-toast button[aria-label]").all()) await close.click().catch(() => {});
  await page.locator('[data-testid="stop-run"]').click();
  await page.locator('[data-testid="stop-confirm"]').waitFor();
  await page.waitForTimeout(100);
}

/** Editor mode: the Project panel (Cmd+1 when another tool window is open), then a click on the row of `name`. */
const openFromTree = async (page, name) => {
  if (!(await page.locator(".proj").count())) await page.keyboard.press("Meta+1");
  const row = page.locator(".proj-row", { has: page.locator(".ui-tree-row__main", { hasText: new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`) }) }).first();
  await row.click();
};

/**
 * The open editor shows `expected`: its text is in the document, at least one line is on screen with a real size, and the
 * text colour stands out from the editor's background. (1.15.0 opened some files with an empty editor; see FileTab.)
 */
const editorShows = (expected) => async (page) => {
  const s = await page.evaluate(() => {
    const tab = [...document.querySelectorAll(".file-tab")].find((e) => e.getClientRects().length);
    const cm = tab?.querySelector(".cm-editor");
    if (!cm) return { cm: false, message: tab?.querySelector(".ui-empty")?.textContent ?? "" };
    const line = [...cm.querySelectorAll(".cm-line")].find((l) => l.textContent && l.getBoundingClientRect().height > 0);
    const r = cm.getBoundingClientRect();
    return { cm: true, text: cm.querySelector(".cm-content")?.textContent ?? "", h: r.height, w: r.width, line: !!line, color: line ? getComputedStyle(line).color : "", bg: getComputedStyle(cm).backgroundColor };
  });
  if (!s.cm) return [`editor: no editor on screen${s.message ? ` (it says: ${s.message})` : ""}`];
  const out = [];
  if (!s.text.includes(expected)) out.push(`editor: the document does not contain "${expected}" (it has ${JSON.stringify(s.text.slice(0, 40))})`);
  if (s.h < 120 || s.w < 200) out.push(`editor: the editor is ${Math.round(s.w)}x${Math.round(s.h)} px`);
  if (!s.line) out.push("editor: no line with text is on screen");
  if (s.color && s.color === s.bg) out.push(`editor: text colour equals the background (${s.color})`);
  return out;
};

const openRun = async (page, which = "first") => {
  await page.locator(".run-card, .run-row__main")[which]().click();
  await page.locator('[data-testid="composer"]').first().waitFor();
};

/** The busy run has finished: its summary card above the transcript is folded so the conversation has the room. */
async function busyDone(page) {
  await openRun(page);
  await page.getByText("The first test run failed", { exact: false }).first().waitFor({ timeout: 30000 });
  const summary = page.locator('.runsummary__toggle[aria-expanded="true"]');
  if (await summary.count()) await summary.first().click();
  await page.waitForTimeout(600);
}

/** Scrolls up into the streaming answer (its top above the view, its end below) and watches the view while deltas arrive. */
async function streamReadCheck(page) {
  const scroller = page.locator('[data-testid="transcript"] .ui-scroll__viewport').first();
  const box = await scroller.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, -260);
  await page.waitForTimeout(300);
  const spans = await scroller.evaluate((el) => {
    const rows = [...el.querySelectorAll(".transcript__row")];
    const last = rows.sort((a, b) => Number(a.dataset.index) - Number(b.dataset.index)).pop();
    const r = last?.getBoundingClientRect();
    const v = el.getBoundingClientRect();
    return !!r && r.top < v.top && r.bottom > v.bottom;
  });
  if (!spans) return ["stream-read: the streaming answer does not span the view (the scenario is too short for this window)"];
  const before = await scroller.evaluate((el) => el.scrollTop);
  await page.waitForTimeout(1600);
  const after = await scroller.evaluate((el) => el.scrollTop);
  const still = await page.locator(".msg--agent[data-streaming]").count();
  const out = [];
  if (!still) out.push("stream-read: the answer finished before the view was watched");
  if (Math.abs(after - before) > 1) out.push(`stream-read: the view slid ${Math.round(after - before)} px while the answer streamed above the fold`);
  return out;
}

/** Every activity row: a button with aria-expanded, one line when folded, nothing wider than the transcript. */
async function transcriptChecks(page) {
  return page.evaluate(() => {
    const out = [];
    for (const scroller of document.querySelectorAll('[data-testid="transcript"] .ui-scroll__viewport')) {
      if (scroller.scrollWidth > scroller.clientWidth + 1) out.push(`the transcript scrolls sideways (${scroller.scrollWidth} > ${scroller.clientWidth})`);
      const box = scroller.getBoundingClientRect();
      for (const head of scroller.querySelectorAll(".act__head, .act-call__head")) {
        const r = head.getBoundingClientRect();
        if (r.right > box.right + 1) out.push(`an activity row sticks out of the transcript: "${head.textContent.trim().slice(0, 40)}"`);
        if (head.matches(".act__head") && !head.hasAttribute("aria-expanded")) out.push(`a group row has no aria-expanded: "${head.textContent.trim().slice(0, 40)}"`);
      }
      for (const group of scroller.querySelectorAll(".act:not([data-open])")) if (group.querySelector(".act__list")) out.push("a folded group renders its body");
    }
    return out;
  });
}

/** Opens the first group and then the failing call of the group that has one; the pressed toggle must not move on screen. */
async function toggleChecks(page, { name, out: dir }) {
  const out = [];
  const press = async (locator, what) => {
    await locator.scrollIntoViewIfNeeded();
    await page.waitForTimeout(150);
    const before = await locator.boundingBox();
    await locator.click();
    await page.waitForTimeout(400);
    const after = await locator.boundingBox();
    if (!before || !after) return out.push(`${what}: the toggle is gone after the click`);
    if (Math.abs(after.y - before.y) > 2) out.push(`${what}: the toggle moved ${Math.round(after.y - before.y)} px when pressed`);
    // the next step scrolls by script: a focus left behind would be reported as a focused control off screen
    await page.evaluate(() => document.activeElement?.blur?.());
  };
  const first = page.locator(".act__head").first();
  await press(first, "open the first group");
  if ((await first.getAttribute("aria-expanded")) !== "true") out.push("the first group did not open");
  const failing = page.locator('.act-call[data-status="error"] .act-call__head').first();
  if (await failing.count()) {
    await press(failing, "fold the failing call");
    await press(failing, "open the failing call again");
  } else out.push("no failing call to toggle");
  await page.screenshot({ path: path.join(dir, `${name}-opened.png`) });
  out.push(...(await transcriptChecks(page)));
  await press(first, "fold the first group");
  return out;
}

const VIEWS = {
  "agent-run": {
    url: "/?scenario=agent-permission&mode=agent",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").first().click();
      await page.locator('[data-testid="composer"]').waitFor();
      // the request that waits: its card takes the focus when it appears
      await page.locator('section.perm[role="group"]').waitFor();
    },
  },
  // A question that waits for an answer: the focused option and the Send button must be on screen too.
  question: {
    url: "/?scenario=agent-question&mode=agent",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").first().click();
      await page.locator(".perm.q").waitFor();
    },
  },
  // Editor mode: a file opened from the Project tree shows its text, and a secret file shows it after one click on Reveal.
  "editor-file": {
    url: "/?scenario=agent-normal&mode=editor",
    steps: async (page) => {
      await openFromTree(page, ".gitignore");
      await page.locator(".file-tab .cm-editor").first().waitFor();
    },
    check: editorShows("node_modules/"),
  },
  "editor-secret": {
    url: "/?scenario=agent-normal&mode=editor",
    steps: async (page) => {
      await openFromTree(page, ".env");
      await page.locator(".file-tab .ui-empty button").first().click();
      await page.locator(".file-tab .cm-editor").first().waitFor();
    },
    check: editorShows("SECRET=1"),
  },
  dashboard: {
    url: "/?scenario=agent-normal&mode=editor",
    // the Commit panel closed, so the Dashboard has the width of the window
    storage: { "intely.layout.panel": "0" },
    steps: async (page) => {
      await page.locator('[data-testid="dashboard"]').waitFor();
    },
  },
  "new-run": {
    url: "/?scenario=agent-normal&mode=agent",
    steps: async (page) => {
      await page.locator(".sessions__bar .ui-btn").last().click();
      await page.locator('[role="dialog"]').waitFor();
    },
    check: newRunWidths,
  },
  // A plan that waits for approval: the title, the mode to continue in and Approve are on screen together; the plan scrolls inside the card.
  plan: {
    url: "/?scenario=agent-plan&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('[data-testid="plan-approval"]').waitFor();
    },
  },
  // Two requests at once: the first has the focus; then the keyboard sequence.
  "two-requests": {
    url: "/?scenario=agent-two-requests&mode=agent",
    steps: async (page) => {
      await openRun(page);
      // the person looks at the run (the focus leaves the run list) before the requests arrive
      await page.locator('[data-testid="transcript"]').first().click({ position: { x: 20, y: 20 } });
      await page.locator("section.perm").nth(1).waitFor({ timeout: 15000 });
    },
    sequence: twoRequestSequence,
  },
  // What is asked does not fit on a line: a 200-character path, a command of several long lines.
  "long-path": {
    url: "/?scenario=agent-long-path&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('section.perm[role="group"]').waitFor();
    },
  },
  "long-command": {
    url: "/?scenario=agent-long-command&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('section.perm[role="group"]').waitFor();
    },
  },
  // The confirm cards of the tier-2 stops: a secret file to read, a .env to change, a flagged CLI command, a card without the
  // run-wide choice, and the second step of the run-wide choice. Deny holds the focus, never a run-wide button.
  "stop-read": { url: "/?scenario=agent-stop-read&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  "stop-edit": { url: "/?scenario=agent-stop-edit&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  "stop-cli": { url: "/?scenario=agent-stop-cli&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  "stop-once": { url: "/?scenario=agent-stop-once&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  // Ask more, block less: a refusal of Automatic as a card (with "like this"), a capped role, the second step of "everything", the chip
  "stop-command": { url: "/?scenario=agent-stop-command&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  "stop-role": { url: "/?scenario=agent-stop-role&mode=agent", steps: async (page) => { await openRun(page); await page.locator("section.perm[data-stop]").waitFor(); } },
  "stop-everything": {
    url: "/?scenario=agent-stop-command&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator("section.perm[data-stop]").waitFor();
      await page.locator('[data-testid="perm-all"]').click();
      await page.locator('[data-testid="stop-confirm"]').waitFor();
    },
    check: async (page) => ((await page.evaluate(() => document.activeElement?.hasAttribute("data-stop-cancel"))) ? [] : ["everything: the focus is not on Cancel in the second step"]),
  },
  "accept-all-chip": { url: "/?scenario=agent-accept-all&mode=agent", steps: async (page) => { await openRun(page); await page.locator('[data-testid="accept-all-chip"]').waitFor(); } },
  "stop-confirm": {
    url: "/?scenario=agent-stop-read&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator("section.perm[data-stop]").waitFor();
      await stopSecondStep(page);
    },
    check: async (page) => ((await page.evaluate(() => document.activeElement?.hasAttribute("data-stop-cancel"))) ? [] : ["confirm: the focus is not on Cancel in the second step"]),
  },
  // A run at work (no request): the header, the composer and the transcript of a running run.
  running: {
    url: "/?scenario=agent-notes&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('[data-testid="transcript"]').waitFor();
    },
  },
  // Review 3: the person clicked into the empty composer; a request arrives; they type. Nothing is answered, nothing is lost.
  "empty-composer": {
    url: "/?scenario=agent-late-request&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('[data-testid="composer"] textarea').first().click();
    },
    sequence: emptyComposerSequence,
  },
  // The person types while a request arrives: the composer keeps the focus and every key.
  typing: {
    url: "/?scenario=agent-late-request&mode=agent",
    sizes: [[960, 600], [1440, 900]],
    steps: async (page) => {
      await openRun(page);
    },
    sequence: typingSequence,
  },
  // A finished run (its summary card sits above the transcript) and a throttled one (the notice sits above the composer).
  finished: {
    url: "/?scenario=agent-normal&mode=agent",
    steps: async (page) => {
      await openRun(page, "last");
      await page.locator('[data-testid="transcript"]').waitFor();
    },
  },
  throttle: {
    url: "/?scenario=agent-throttle&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.locator('.chat > .banner[data-tone="warn"]').waitFor();
    },
  },
  // A long unattended run (thinking, reads, searches, a long shell script, edits, a failing test, a blocked commit, an MCP call)
  // that has finished: the transcript reads as prose with quiet activity rows between (Compact, the default).
  busy: {
    url: "/?scenario=agent-busy&mode=agent",
    steps: busyDone,
    check: transcriptChecks,
  },
  // The same finished run, opened up: the first activity group, then the failing command in it; the toggle pressed must stay
  // where it was on screen (the audit fails on a jump of more than 2 px), and the transcript must not scroll sideways.
  "busy-open": {
    url: "/?scenario=agent-busy&mode=agent",
    steps: busyDone,
    check: transcriptChecks,
    sequence: toggleChecks,
  },
  // The middle of the same run (its first message and the activity around it): the before/after shot of the PR.
  "busy-mid": {
    url: "/?scenario=agent-busy&mode=agent",
    steps: async (page) => {
      await busyDone(page);
      // from the top (a row far above is not drawn by the virtual list until it comes near)
      await page.evaluate(() => { const el = document.querySelector('[data-testid="transcript"] .ui-scroll__viewport'); if (el) el.scrollTop = 0; });
      await page.waitForTimeout(400);
      await page.getByText("The total is formatted with", { exact: false }).first().evaluate((el) => el.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.querySelector('[data-testid="transcript"] .ui-scroll__viewport')?.scrollBy(0, -90));
      await page.waitForTimeout(500);
    },
  },
  // A long answer streams while the person has scrolled up into it (its row spans the fold): the view must not slide with the
  // stream (the virtualiser compensates only rows wholly above the fold).
  "stream-read": {
    url: "/?scenario=agent-long-reply&mode=agent",
    sizes: [[1440, 900], [960, 600]],
    steps: async (page) => {
      await openRun(page);
      await page.getByText("Paragraph 12:", { exact: false }).first().waitFor({ timeout: 30000 });
    },
    check: streamReadCheck,
  },
  // Settings > Appearance > Tool activity: Detailed. Every call is its own card again (the view of 1.15).
  "busy-detailed": {
    url: "/?scenario=agent-busy&mode=agent",
    storage: { "intely.appearance": JSON.stringify({ toolActivity: "detailed" }) },
    steps: busyDone,
    check: async (page) => ((await page.locator(".act").count()) ? ["detailed: an activity group is shown in the Detailed view"] : []),
  },
  // The same run while a command still runs: the activity row shows one live line with the newest step.
  "busy-live": {
    url: "/?scenario=agent-busy-live&mode=agent",
    steps: async (page) => {
      await openRun(page);
      await page.getByText("I update it and run the tests again", { exact: false }).first().waitFor({ timeout: 30000 });
      await page.locator(".act[data-live]").waitFor();
      await page.waitForTimeout(800);
    },
    check: transcriptChecks,
  },
  // Two panes on top of each other: a waiting run above, a finished one below. Each keeps a transcript worth reading.
  stacked: {
    url: "/?scenario=agent-permission&mode=agent",
    sizes: [[1440, 900]],
    minRoom: 150,
    steps: async (page) => {
      await openRun(page);
      // the fourth layout of the switcher is "two rows"
      await page.locator('[data-testid="pane-bar"] [role="radio"]').nth(3).click();
      await page.locator('[data-testid="run-pane"]').nth(1).waitFor();
      await page.locator('[data-testid="run-pane"]').nth(1).click({ position: { x: 40, y: 60 } });
      await page.locator(".run-card, .run-row__main").last().click();
      await page.locator('[data-testid="run-pane"] [data-testid="composer"]').nth(1).waitFor();
      await page.locator('[data-testid="run-pane"] section.perm[role="group"]').waitFor();
    },
  },
};
// The context meter and the plan usage of the bottom bar (the mock's demo numbers): the ring's popover on the live run, on a
// finished run past the warning colour, and the plan-usage popover with the three states of a bar item beside it.
const openRing = async (page, percent) => {
  const ring = page.locator('[data-testid="context-ring"]');
  await ring.filter({ hasText: `${percent}%` }).waitFor({ timeout: 20_000 });
  await ring.click();
  await page.locator('[data-testid="context-meter"]').waitFor();
};
Object.assign(VIEWS, {
  "context-meter": {
    url: "/?scenario=agent-normal&mode=agent",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").first().click();
      await openRing(page, 31);
    },
  },
  "context-meter-warn": {
    url: "/?scenario=agent-normal&mode=agent",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").filter({ hasText: "Which routes" }).first().click();
      await openRing(page, 78);
      await page.locator('[data-testid="context-meter-pace"]').waitFor();
    },
  },
  // two 31-character model-class labels in the bar and eight rows in the popover (the mock's ?planRows=many)
  "plan-usage-many": {
    url: "/?scenario=agent-normal&mode=agent&planRows=many",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").first().click();
      await page.locator('[data-testid="plan-item-weekly"]').waitFor({ timeout: 20_000 });
      await page.locator('[data-testid="plan-item-scoped"]').first().click();
      await page.locator('[data-testid="plan-usage"]').waitFor();
    },
  },
  "plan-usage": {
    url: "/?scenario=agent-normal&mode=agent",
    steps: async (page) => {
      await page.locator(".run-card, .run-row__main").first().click();
      await page.locator('[data-testid="plan-item-weekly"]').waitFor({ timeout: 20_000 });
      await page.locator('[data-testid="plan-item-scoped"]').first().click();
      await page.locator('[data-testid="plan-usage"]').waitFor();
    },
  },
});
const SIZES = [[1440, 900], [1100, 700], [960, 600]];

const dir = arg("dir");
const out = arg("out", ".scratch/refresh-shots");
const locale = arg("locale", "");
const scale = Number(arg("scale", "1"));
const only = arg("only", Object.keys(VIEWS).join(",")).split(",");
const skins = arg("skins", "standard,glass").split(",");
const themes = arg("themes", "dark,light").split(",");
const sizeFilter = arg("sizes", "");
const sizesOf = (spec) => (spec.sizes ?? SIZES).filter(([w, h]) => !sizeFilter || sizeFilter.split(",").includes(`${w}x${h}`));
fs.mkdirSync(out, { recursive: true });
const served = dir ? await serve(dir) : null;
const base = served?.base ?? arg("base", "http://localhost:1420");
const browser = await loadChromium().launch();
let failed = 0;

for (const view of only) {
  const spec = VIEWS[view];
  if (!spec) {
    console.log(`FAIL  unknown view ${view}`);
    failed++;
    continue;
  }
  for (const skin of skins) {
    for (const theme of themes) {
      for (const [w, h] of sizesOf(spec)) {
        const ctx = await browser.newContext({ viewport: { width: w, height: h }, colorScheme: theme, deviceScaleFactor: scale });
        await ctx.addInitScript(([t, l, extra]) => {
          try {
            localStorage.setItem("intely.theme", t);
            if (l) localStorage.setItem("intely.locale", l);
            for (const [k, v] of Object.entries(extra)) localStorage.setItem(k, v);
          } catch {
            /* blocked storage: the defaults show */
          }
        }, [theme, locale, spec.storage ?? {}]);
        await ctx.addInitScript(focusWatch);
        const page = await ctx.newPage();
        const errors = [];
        page.on("pageerror", (e) => errors.push(e.message));
        const name = `${view}-${skin}-${theme}-${w}x${h}${locale ? `-${locale}` : ""}`;
        try {
          await page.goto(`${base}${spec.url}&skin=${skin}`);
          await page.locator('[data-testid="shell"]').waitFor();
          await spec.steps(page);
          // Toasts cover what is under them for a few seconds: close them before the shot, with a click event that does not
          // move the keyboard focus (a real click would take it off the request card the audit is about to check).
          for (const close of await page.locator(".ui-toast button[aria-label]").all()) await close.dispatchEvent("click").catch(() => {});
          await page.waitForTimeout(900);
          await page.screenshot({ path: path.join(out, `${name}.png`) });
          const minRoom = spec.minRoom ?? 200;
          const a = await page.evaluate(audit, { minRoom });
          const findings = [...a.low.map((l) => `contrast ${l}`), ...a.covered, ...(a.hscroll ? ["the page scrolls sideways"] : [])];
          if (spec.check) findings.push(...(await spec.check(page)));
          // every moment of focus on a control nobody could see, since the page loaded (sampled per frame and per focus() call)
          for (const b of await page.evaluate(() => window.__focusBad ?? [])) findings.push(`transient focus: "${b.label}" had the focus while ${b.why} (${b.how}, ${b.at} ms)`);
          if (spec.sequence) findings.push(...(await spec.sequence(page, { name, out, minRoom })));
          findings.push(...errors.map((e) => `page error: ${e}`));
          // header / composer / visible transcript of each pane, for the record
          const sizes = a.sizes.map((s) => `${s.header}/${s.composer}/${s.transcript}`).join("  ");
          console.log(`${findings.length ? "FAIL" : "PASS"}  ${name}${sizes ? `  [header/composer/visible transcript ${sizes}]` : ""}${findings.map((f) => `\n      ${f}`).join("")}`);
          if (findings.length) failed++;
        } catch (e) {
          console.log(`FAIL  ${name}\n      ${String(e.message).split("\n")[0]}`);
          failed++;
        }
        await ctx.close();
      }
    }
  }
}

await browser.close();
served?.close();
console.log(failed ? `${failed} shot(s) with findings` : "all shots clean");
process.exit(failed ? 1 : 0);
