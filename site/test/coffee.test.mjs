// The "Buy me a coffee" button: in the header of every page, in the language of the page, a plain link to the one address in site.config.json.
// node --test site/test/coffee.test.mjs   (builds into a temporary directory; no network)
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, before, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const { coffeeUrl } = JSON.parse(readFileSync(join(ROOT, 'site.config.json'), 'utf8'));

describe('the coffee button', () => {
  let dist;
  let pages;
  before(() => {
    dist = mkdtempSync(join(tmpdir(), 'site-coffee-'));
    execFileSync('node', [join(ROOT, 'scripts/build.mjs')], { cwd: ROOT, env: { ...process.env, SITE_DIST_DIR: dist }, stdio: 'pipe' });
    pages = readdirSync(dist, { recursive: true }).filter((f) => f.endsWith('.html'));
  });
  after(() => rmSync(dist, { recursive: true, force: true }));

  it('is in the header of every page, once, in the language of the page', () => {
    assert.ok(pages.length >= 13, String(pages.length));
    for (const page of pages) {
      const html = readFileSync(join(dist, page), 'utf8');
      const header = html.slice(html.indexOf('<header class="site-header"'), html.indexOf('</header>'));
      const [button, ...more] = header.match(/<a class="btn btn-sm coffee-btn"[\s\S]*?<\/a>/g) ?? [];
      assert.ok(button, page);
      assert.equal(more.length, 0, page);
      assert.ok(button.includes(`href="${coffeeUrl}"`) && button.includes('rel="noopener noreferrer"'), page);
      assert.ok(button.includes(`<span>${/<html[^>]* lang="hu"/.test(html) ? 'Hívj meg egy kávéra' : 'Buy me a coffee'}</span>`), page);
      // a link, not an embed
      assert.equal(html.split(coffeeUrl).length, 2, page);
      assert.ok(!/<(script|img|iframe|link)[^>]*buymeacoffee/.test(html), page);
    }
  });

  it('is the address of the README too', () => {
    assert.equal(coffeeUrl, 'https://buymeacoffee.com/fecnysmith');
    assert.ok(readFileSync(join(ROOT, '../README.md'), 'utf8').includes(`](${coffeeUrl})`));
  });
});
