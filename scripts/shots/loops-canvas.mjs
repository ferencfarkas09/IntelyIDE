#!/usr/bin/env node
// Screenshots and a frame-time measurement of the loop designer canvas, from demo data only (no workspace, no app build).
// Starts the Vite dev server for the stand-alone demo page (ui/src/modules/loops/canvas/demo) and drives it with Playwright.
//
//   node scripts/shots/loops-canvas.mjs [--out docs/screenshots/loops-canvas] [--only empty,build,parallel,invalid,run] [--langs en,hu]
//                                       [--perf] [--perf-only] [--max-p95 <ms>] [--port 14310]
//
// Writes <scenario>-<dark|light>.png (hu: <scenario>-hu-<theme>.png) at 1.5x. --perf drags one step of a 200-step loop through
// 120 pointer moves and writes perf.json (frame times from requestAnimationFrame); with --max-p95 it exits 1 when the 95th
// percentile frame time is above that many milliseconds. Playwright is not a dependency of the repository: it is found on
// the normal module path, or at $PLAYWRIGHT_MODULE (the cloud sessions have it pre-installed).
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const args = process.argv.slice(2);
const opt = (name, def) => (args.includes(name) ? args[args.indexOf(name) + 1] : def);
const flag = (name) => args.includes(name);
const out = resolve(ROOT, opt("--out", "docs/screenshots/loops-canvas"));
const port = Number(opt("--port", "14310"));
const only = opt("--only", "empty,build,parallel,invalid,run").split(",");
const langs = opt("--langs", "en,hu").split(",");
const perfOnly = flag("--perf-only");
const doPerf = flag("--perf") || perfOnly;
const maxP95 = opt("--max-p95", "") === "" ? null : Number(opt("--max-p95", ""));

const require = createRequire(import.meta.url);
let playwright;
for (const id of [process.env.PLAYWRIGHT_MODULE, "playwright", "/opt/node-tools/node_modules/playwright"].filter(Boolean)) {
  try {
    playwright = require(id);
    break;
  } catch {
    /* try the next */
  }
}
if (!playwright) {
  console.error("loops-canvas shots: Playwright was not found (set PLAYWRIGHT_MODULE)");
  process.exit(2);
}

const base = `http://127.0.0.1:${port}/src/modules/loops/canvas/demo/index.html`;
const vite = spawn("pnpm", ["--dir", join(ROOT, "ui"), "exec", "vite", "--port", String(port), "--strictPort", "--host", "127.0.0.1"], { stdio: ["ignore", "pipe", "pipe"], detached: true, env: { ...process.env, BROWSER: "none" } });
let viteLog = "";
vite.stdout.on("data", (d) => (viteLog += d));
vite.stderr.on("data", (d) => (viteLog += d));
const stop = () => {
  try {
    process.kill(-vite.pid, "SIGTERM"); // the whole group: pnpm starts vite as a child
  } catch {
    /* already gone */
  }
};
process.on("exit", stop);

async function waitForServer() {
  for (let i = 0; i < 120; i++) {
    try {
      if ((await fetch(base)).ok) return;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`vite did not start:\n${viteLog.slice(-2000)}`);
}

const percentile = (xs, p) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))];
};

try {
  await waitForServer();
  mkdirSync(out, { recursive: true });
  const browser = await playwright.chromium.launch();
  const written = [];

  if (!perfOnly) {
    for (const lang of langs) {
      for (const theme of ["dark", "light"]) {
        // Hungarian: the parallel loop and the validation errors are enough to show the strings fit.
        const list = lang === "en" ? only : only.filter((s) => ["parallel", "invalid"].includes(s));
        for (const s of list) {
          const ctx = await browser.newContext({ viewport: { width: 1440, height: 860 }, deviceScaleFactor: 1.5, reducedMotion: "reduce", colorScheme: theme });
          const page = await ctx.newPage();
          await page.goto(`${base}?s=${s}&theme=${theme}&lang=${lang}`);
          await page.waitForFunction(() => window.__lc && document.querySelector(".lc-stage"), null, { timeout: 30000 });
          await page.waitForTimeout(400);
          const name = `${s}-${lang === "en" ? "" : `${lang}-`}${theme}.png`;
          await page.locator(".lc").screenshot({ path: join(out, name) });
          written.push(name);
          await ctx.close();
        }
      }
    }
  }

  let perf = null;
  if (doPerf) {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 860 }, deviceScaleFactor: 1, reducedMotion: "reduce" });
    const page = await ctx.newPage();
    await page.goto(`${base}?s=big&theme=dark`);
    await page.waitForFunction(() => window.__lc && document.querySelectorAll(".lc-node").length > 0, null, { timeout: 30000 });
    // Zoom to a readable level and pick a node near the middle of the screen.
    await page.evaluate(() => {
      const s = window.__lc;
      s.setView({ x: 20, y: 20, k: 0.8 });
    });
    await page.waitForTimeout(300);
    const box = await page.evaluate(() => {
      const n = [...document.querySelectorAll(".lc-node")].find((el) => {
        const r = el.getBoundingClientRect();
        return r.left > 200 && r.top > 120 && r.right < 1000 && r.bottom < 700;
      });
      const r = n.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, id: n.dataset.id };
    });
    await page.evaluate(() => {
      window.__frames = [];
      let last = performance.now();
      const tick = (t) => {
        window.__frames.push(t - last);
        last = t;
        if (!window.__stop) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
    await page.mouse.move(box.x, box.y);
    await page.mouse.down();
    const N = 120;
    for (let i = 1; i <= N; i++) {
      await page.mouse.move(box.x + Math.sin(i / 8) * 140 + i, box.y + Math.cos(i / 10) * 90);
      await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r())));
    }
    await page.mouse.up();
    const frames = await page.evaluate(() => ((window.__stop = true), window.__frames.slice(5)));
    const nodes = await page.evaluate(() => window.__lc.def().nodes.length);
    perf = { nodes, moves: N, frames: frames.length, avgMs: +(frames.reduce((a, b) => a + b, 0) / frames.length).toFixed(2), p50Ms: +percentile(frames, 50).toFixed(2), p95Ms: +percentile(frames, 95).toFixed(2), maxMs: +Math.max(...frames).toFixed(2), renderer: "headless chromium (software)" };
    writeFileSync(join(out, "perf.json"), `${JSON.stringify(perf, null, 2)}\n`);
    await ctx.close();
  }
  await browser.close();
  console.log(written.length ? `wrote ${written.length} screenshots to ${out}` : "no screenshots (perf only)");
  if (perf) console.log(`perf (${perf.nodes} steps): avg ${perf.avgMs} ms, p50 ${perf.p50Ms} ms, p95 ${perf.p95Ms} ms, max ${perf.maxMs} ms`);
  if (perf && maxP95 !== null && perf.p95Ms > maxP95) {
    console.error(`p95 frame time ${perf.p95Ms} ms is above ${maxP95} ms`);
    process.exitCode = 1;
  }
} finally {
  stop();
}
