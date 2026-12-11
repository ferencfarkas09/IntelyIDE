#!/usr/bin/env node
// Demo-data screenshots of "Let this run use Chrome / Terminal" (Settings > Computer use, the New run switches, the run header chip and a
// card), light and dark, from the UI's own mock IPC (no backend, no real browser). The browser dev server is the only thing needed:
//
//   pnpm --dir ui exec vite --port 1420 &            # then
//   node scripts/shots/computer.mjs [--url http://localhost:1420/] [--out .scratch/shots/computer] [--lang en|hu]
//
// Needs `playwright` (resolvable from NODE_PATH or the repo). Files: computer-<shot>-<dark|light>.png at 2x. Not part of the README tour.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const URL_ = arg("url", "http://localhost:1420/");
const OUT = resolve(arg("out", ".scratch/shots/computer"));
const LANG = arg("lang", "en");
mkdirSync(OUT, { recursive: true });
const { chromium } = createRequire(import.meta.url)("playwright");

const browser = await chromium.launch();
for (const theme of ["dark", "light"]) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 }, deviceScaleFactor: 2, colorScheme: theme });
  await ctx.addInitScript(([t, l]) => {
    localStorage.setItem("intely.theme", t);
    localStorage.setItem("intely.lang", l);
    localStorage.setItem("intely.extra.computer.use", "1");
  }, [theme, LANG]);
  const p = await ctx.newPage();
  const shot = (name) => p.screenshot({ path: join(OUT, `computer-${name}${LANG === "en" ? "" : `-${LANG}`}-${theme}.png`) });
  await p.goto(URL_, { waitUntil: "load" });
  await p.waitForTimeout(2500);

  // Settings > Computer use: the toggle, what each surface is, the screen gap, the sensitive list the person can extend
  await p.getByRole("button", { name: /^(Settings|Beállítások)/ }).first().click();
  await p.getByRole("button", { name: /(Computer use|Számítógép használata)/ }).first().click();
  await p.getByTestId("computer-host-input").waitFor({ timeout: 5000 });
  await p.getByTestId("computer-host-input").fill("intranet.corp.example");
  await p.getByTestId("computer-host-add").click();
  await p.waitForTimeout(300);
  await shot("settings");
  await ctx.close();
}
await browser.close();
console.log(`wrote ${OUT}`);
