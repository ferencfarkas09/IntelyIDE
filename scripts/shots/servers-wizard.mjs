#!/usr/bin/env node
// Demo-data screenshots of the managed-servers wizard and the server card states, light and dark, from the UI's own mock IPC (no backend,
// no real host: build1.example.test and friends). The browser dev server is the only thing needed:
//
//   pnpm --dir ui exec vite --port 1420 &            # then
//   node scripts/shots/servers-wizard.mjs [--url http://localhost:1420/] [--out .scratch/shots/servers-wizard]
//
// Needs `playwright` (resolvable from NODE_PATH or the repo). Files: servers-<shot>-<dark|light>.png at 2x. Not part of the README tour
// (scripts/shots/plan.json describes the real-window tour); these are the screenshots for a PR that changes Settings > Servers.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const URL_ = arg("url", "http://localhost:1420/");
const OUT = resolve(arg("out", ".scratch/shots/servers-wizard"));
mkdirSync(OUT, { recursive: true });
const { chromium } = createRequire(import.meta.url)("playwright");

const browser = await chromium.launch();
for (const theme of ["dark", "light"]) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 }, deviceScaleFactor: 2, colorScheme: theme });
  await ctx.addInitScript((t) => localStorage.setItem("intely.theme", t), theme);
  const p = await ctx.newPage();
  const shot = (name) => p.screenshot({ path: join(OUT, `servers-${name}-${theme}.png`) });
  const dialog = () => p.getByRole("dialog").last();
  const servers = (fn, ...a) => p.evaluate(([f, args]) => window.__intelyIpc.servers[f](...args), [fn, a]);

  await p.goto(URL_, { waitUntil: "load" });
  await p.waitForTimeout(2500);
  await p.getByRole("button", { name: /^Settings/ }).first().click();
  await p.getByRole("button", { name: /^Servers$/ }).first().click();
  await p.locator(".srv-card").first().waitFor();

  // the card states
  await servers("setState", "gpu-box", "needsSignIn");
  await servers("setState", "old-box", "hostKeyChanged");
  await p.waitForTimeout(400);
  await shot("cards");

  // the wizard: address, host key, credentials (key, generate, password), done
  await p.getByRole("button", { name: "Add server" }).click();
  await dialog().waitFor();
  await dialog().getByLabel("Name").fill("Build server 2");
  await dialog().getByLabel("Address").fill("build2.example.test");
  await dialog().getByLabel("User").fill("dev");
  await shot("wizard-address");
  await p.getByRole("button", { name: "Read host key" }).click();
  await p.getByRole("button", { name: "Trust this key" }).waitFor();
  await shot("wizard-hostkey");
  await p.getByRole("button", { name: "Trust this key" }).click();
  await p.getByRole("button", { name: "Continue" }).click();
  await dialog().getByRole("heading", { name: "How do you sign in?" }).waitFor();
  await shot("wizard-credentials-key");
  await dialog().getByRole("radio", { name: /Make a new key/ }).check();
  await shot("wizard-credentials-generate");
  await dialog().getByRole("radio", { name: /Remember a password/ }).check();
  await shot("wizard-credentials-password");
  await dialog().getByRole("radio", { name: /existing key or agent/ }).check();
  await p.getByRole("button", { name: "Sign in and check" }).click();
  await dialog().getByRole("heading", { name: "The server is connected" }).waitFor();
  await shot("wizard-done");
  await p.getByRole("button", { name: "Finish" }).click();

  // a changed host key: no Trust button, the forget flow behind a typed host
  await p.getByRole("button", { name: "Add server" }).click();
  await dialog().waitFor();
  await dialog().getByLabel("Name").fill("Changed box");
  await dialog().getByLabel("Address").fill("changed.example.test");
  await dialog().getByLabel("User").fill("dev");
  await p.getByRole("button", { name: "Read host key" }).click();
  await p.getByText("The host key has changed").waitFor();
  await shot("wizard-hostkey-changed");
  await ctx.close();
}
await browser.close();
console.log(`written to ${OUT}`);
