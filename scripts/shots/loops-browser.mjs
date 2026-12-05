#!/usr/bin/env node
// Screenshots of the Loops window from DEMO DATA, in light and dark: the browser build of the UI runs the in-memory demo backend
// (`ui/src/modules/loops/mock.ts`, `?loops=demo`), so no repository, secret or real run is shown. The repo's WKWebView tours
// (scripts/shots.sh) need a macOS build of the app; this variant needs only a running `pnpm --filter ./ui dev` and Playwright.
//
//   node scripts/shots/loops-browser.mjs [--url http://localhost:5173] [--out docs/loops-screenshots]
//
// Files: loops-<shot>-<light|dark>.png at 1440x900: design, run, gate, deliver, history, and (from the `cards` scenario)
// script (the Ask-mode confirmation card), trust (the start dialog's list of what a script runs), deliver-secrets (secret-named
// tracked file, every push URL, unsigned) and interrupted ("Delivery interrupted: did it happen?").
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const url = arg("url", "http://localhost:5173");
const out = arg("out", "docs/loops-screenshots");
mkdirSync(out, { recursive: true });
const { chromium } = createRequire(import.meta.url)("playwright");

const browser = await chromium.launch();
for (const scheme of ["light", "dark"]) {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: scheme });
  // the extra is off by default: the demo switches it on for itself
  await ctx.addInitScript(() => {
    try {
      localStorage.setItem("intely.extra.loops", "1");
    } catch {
      /* private window */
    }
  });
  const page = await ctx.newPage();
  const shot = (name) => page.screenshot({ path: `${out}/loops-${name}-${scheme}.png` });
  await page.goto(`${url}/?scenario=normal&loops=demo`);
  await page.waitForSelector('[data-testid="loops-tab"]');
  await page.getByRole("button", { name: "New loop" }).first().click();
  await page.getByRole("button", { name: "Use the template Build and review" }).click();
  await page.waitForSelector('[data-testid="loops-editor"]');
  await page.waitForTimeout(500);
  await shot("design");
  await page.getByRole("tab", { name: /Runs/ }).click();
  await page.waitForSelector(".loops-runbtn");
  await page.waitForTimeout(400);
  await shot("run");
  await page.locator(".loops-runbtn").nth(2).click();
  await page.waitForSelector('[data-testid="loops-gate"]');
  await page.waitForTimeout(900);
  await shot("gate");
  await page.locator(".loops-runbtn").nth(1).click();
  await page.waitForSelector('[data-testid="loops-deliver"]');
  await page.getByRole("button", { name: "Deliver…" }).click();
  await page.waitForSelector('[data-testid="loops-confirm"]');
  await page.waitForTimeout(300);
  await shot("deliver");
  await page.keyboard.press("Escape");
  await page.getByRole("tab", { name: /History/ }).click();
  await page.waitForSelector('[role="grid"]');
  await page.waitForTimeout(300);
  await shot("history");
  // ---- the cards scenario: a script waiting in Ask mode, an interrupted delivery, a plan with a secret-named file ----
  await page.goto(`${url}/?scenario=normal&loops=cards`);
  await page.waitForSelector('[data-testid="loops-tab"]');
  await page.getByRole("tab", { name: /Runs/ }).click();
  await page.waitForSelector(".loops-runbtn");
  await page.locator(".loops-runbtn", { hasText: "r-tests-confirm" }).click();
  await page.waitForSelector('[data-testid="loops-script-card"]');
  await page.waitForTimeout(900);
  await shot("script");
  await page.locator(".loops-runbtn", { hasText: "r-docs-interrupted" }).click();
  await page.waitForSelector('[data-testid="loops-delivering"]');
  await page.getByRole("button", { name: "Check the remote" }).click();
  await page.waitForSelector('[data-testid="loops-check"]');
  await page.waitForTimeout(300);
  await shot("interrupted");
  await page.locator(".loops-runbtn", { hasText: "r-docs-refresh" }).click();
  await page.waitForSelector('[data-testid="loops-deliver"]');
  await page.getByRole("button", { name: "Deliver…" }).click();
  await page.waitForSelector('[data-testid="loops-confirm-sensitive"]');
  await page.waitForTimeout(300);
  await shot("deliver-secrets");
  await page.keyboard.press("Escape");
  await page.getByRole("tab", { name: /Design/ }).click();
  await page.locator(".loops-lib__open").first().click();
  await page.waitForSelector('[data-testid="loops-editor"]');
  await page.waitForTimeout(300);
  await page.getByRole("button", { name: /^Start/ }).first().click();
  await page.waitForSelector('[data-testid="loops-trust"]');
  await page.waitForTimeout(300);
  await shot("trust");
  await ctx.close();
}
await browser.close();
