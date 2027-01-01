// The Mascote page: reachable from every page in the same language, its pictures are files of the site, and the number of
// characters comes from site.config.json only.
// node --test site/test/mascote.test.mjs   (builds into a temporary directory; no network)
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, before, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const cfg = JSON.parse(readFileSync(join(ROOT, 'site.config.json'), 'utf8')).mascote;

describe('the Mascote page', () => {
  let dist;
  const page = (path) => readFileSync(join(dist, path, 'index.html'), 'utf8');
  before(() => {
    dist = mkdtempSync(join(tmpdir(), 'site-mascote-'));
    execFileSync('node', [join(ROOT, 'scripts/build.mjs')], { cwd: ROOT, env: { ...process.env, SITE_DIST_DIR: dist }, stdio: 'pipe' });
  });
  after(() => rmSync(dist, { recursive: true, force: true }));

  for (const [lang, dir, text] of [['en', '', 'characters'], ['hu', 'hu', 'figura']]) {
    it(`${lang}: links to the live page, the repository and npm, and names the number of characters`, () => {
      const html = page(join(dir, 'mascote'));
      for (const url of [cfg.demoUrl, cfg.repoUrl, cfg.npmUrl]) assert.ok(html.includes(`href="${url}"`), url);
      assert.ok(html.includes(`<strong>${cfg.characters} ${text}</strong>`));
    });

    it(`${lang}: every picture is a file of the site, has a text and a size`, () => {
      const imgs = [...page(join(dir, 'mascote')).matchAll(/<img [^>]*assets\/img\/mascote\/[^>]*>/g)].map((m) => m[0]);
      assert.equal(imgs.length, 11);
      for (const img of imgs) {
        assert.ok(existsSync(join(dist, 'assets', /assets\/(img\/mascote\/[^"]+)"/.exec(img)[1])), img);
        assert.match(img, / alt="[^"]{5,}" width="\d+" height="\d+"/);
      }
    });

    it(`${lang}: the menu, the footer and the home page lead to it`, () => {
      // own links are relative; the live page's address starts with https
      const own = (path) => [...page(path).matchAll(/href="(?!https)([^"]*mascote\/)"/g)].map((m) => join('/', path, m[1]));
      assert.deepEqual(own(dir), Array(3).fill(join('/', dir, 'mascote/')));
      assert.deepEqual(own(join(dir, 'intelyide')), Array(2).fill(join('/', dir, 'mascote/')));
    });
  }

  it('the source texts carry the token, not the number', () => {
    for (const lang of ['en', 'hu']) assert.ok(!readFileSync(join(ROOT, `src/content/${lang}.mjs`), 'utf8').includes(String(cfg.characters)));
  });
});
