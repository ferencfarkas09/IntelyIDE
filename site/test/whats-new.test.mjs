// The "New in 1.18" part of the IntelyIDE page, and the "New in 1.17" and "New in 1.16" sections under it: the sections exist in both languages, the copy promises no more than the changelog and
// the safety model say (what is blocked, what is off by default, what is not built yet), the pictures are there in both themes, and the
// version of the download is never written into the copy (it comes from data/release.json).
// node --test site/test/whats-new.test.mjs   (builds into a temporary directory; no network)
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, before, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import en from '../src/content/en.mjs';
import hu from '../src/content/hu.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const SHOTS = join(ROOT, 'src/static/assets/img/shots');
// the copy as one string, markup included: the phrases checked below have none inside them
const textOf = (node) => JSON.stringify(node);
const release = (t, id) => t.whatsNew.previous.find((p) => p.id === id);
const releases = (t) => [t.whatsNew, ...t.whatsNew.previous];

describe('what is new in 1.18, and in 1.17 and 1.16 before it', () => {
  let dist;
  const pages = {};
  before(() => {
    dist = mkdtempSync(join(tmpdir(), 'site-new-'));
    execFileSync('node', [join(ROOT, 'scripts/build.mjs')], { cwd: ROOT, env: { ...process.env, SITE_DIST_DIR: dist }, stdio: 'pipe' });
    pages.en = readFileSync(join(dist, 'intelyide/index.html'), 'utf8');
    pages.hu = readFileSync(join(dist, 'hu/intelyide/index.html'), 'utf8');
  });
  after(() => rmSync(dist, { recursive: true, force: true }));

  for (const [lang, t] of [['en', en], ['hu', hu]]) {
    it(`${lang}: has the sections, the cards that lead to them, the fixes and the earlier list`, () => {
      const html = pages[lang];
      for (const id of ['new', 'pictures', 'task-list', 'picture-storage', 'also-118', 'new-117', 'less-blocking', 'own-chrome', 'sdk-setup', 'also-117', 'new-116', 'ask', 'runview', 'context', 'remote-servers', 'loops', 'also', 'gallery', 'trust', 'toolkit']) assert.match(html, new RegExp(`<(section|article|div)[^>]* id="${id}"`), id);
      assert.equal(t.whatsNew.since, '1.18');
      assert.equal(t.whatsNew.cards.length, 3);
      assert.deepEqual(t.whatsNew.previous.map((p) => [p.id, p.cards.length, p.fixes.length]), [['new-117', 3, 2], ['new-116', 6, 5]]);
      const at = ['new', 'new-117', 'new-116'].map((id) => html.indexOf(`id="${id}"`));
      assert.ok(at[0] > 0 && at[0] < at[1] && at[1] < at[2], 'the newest release comes first');
      for (const c of releases(t).flatMap((r) => r.cards)) assert.ok(html.includes(`href="#${c.to}"`), c.to);
      assert.equal((html.match(/class="card ncard"/g) ?? []).length, 12);
      assert.equal(t.whatsNew.fixes.length, 2);
      assert.equal(t.whatsNew.earlier.length, 3);
      assert.ok(html.includes(`<summary>${t.whatsNew.earlierH}</summary>`));
      assert.match(html, />(New in 1\.18|Újdonságok az 1\.18-ban)</, 'the nav label and the section follow 1.18');
      assert.match(html, />(New in 1\.17|Újdonságok az 1\.17-ben)</, 'the section before it stays');
      assert.match(html, />(New in 1\.16|Újdonságok az 1\.16-ban)</, 'and the one before that');
      assert.doesNotMatch(html, /<[a-z][^>]* style="/, 'the CSP forbids inline styles');
    });

    it(`${lang}: keeps every point of a folded list on the page`, () => {
      const html = pages[lang];
      assert.ok(html.includes(`<summary>${t.ui.moreDetails}</summary>`));
      for (const f of [...releases(t).flatMap((r) => r.items), ...t.features.items]) for (const x of f.list) assert.ok(html.includes(`<li>${x}</li>`), x.slice(0, 40));
    });

    it(`${lang}: shows the new pictures in both themes, with alt text`, () => {
      const slots = [...t.gallery.items.map((i) => i.slot), ...release(t, 'new-116').items.filter((f) => f.shot.length).map((f) => f.shot[0])];
      for (const s of ['ask-card', 'context-meter', 'servers', 'loops-design', 'loops-run', 'dashboard', 'new-run']) assert.ok(slots.includes(s), s);
      // every width as WebP; the PNG fallback may lack 2880 px where that file would be over the 1 MiB limit of the public tree
      for (const slot of slots) for (const theme of ['light', 'dark']) for (const [w, ext] of [[2880, 'webp'], [1440, 'webp'], [720, 'webp'], [1440, 'png'], [720, 'png']]) assert.ok(existsSync(join(SHOTS, `${slot}-${theme}-${w}.${ext}`)), `${slot}-${theme}-${w}.${ext}`);
      for (const i of t.gallery.items) assert.ok(i.alt.length > 60 && i.cap.length > 20);
      for (const f of release(t, 'new-116').items.filter((x) => x.shot.length)) assert.ok(f.shot[1].length > 80, f.id);
    });

    it(`${lang}: never writes the version of the download into the copy`, () => {
      assert.doesNotMatch(textOf({ hero: t.hero, n: t.whatsNew, g: t.gallery, tr: t.trust }), /1\.1[5678]\.\d/);
    });

    it(`${lang}: has no stale headline and every part has a Hungarian twin of the same size`, () => {
      assert.doesNotMatch(textOf(t.hero) + t.nav.ide.map((n) => n[1]).join(), /1\.1[567]/);
      const shape = (n) => [n.cards.map((c) => c.to), n.items.map((f) => [f.id, f.list.length, f.shot.length]), n.fixes.length];
      assert.deepEqual(shape(t.whatsNew), shape(en.whatsNew));
      assert.deepEqual(t.whatsNew.previous.map(shape), en.whatsNew.previous.map(shape));
    });
  }

  it('promises no more about the asking cards than the safety model: what stays blocked, the phone, best effort', () => {
    const ask = (t) => textOf(release(t, 'new-116').items.find((f) => f.id === 'ask'));
    assert.match(ask(en), /These stay blocked in every mode, whatever you answer: git commits and pushes, keys outside the run, <code>\.git<\/code>/);
    assert.match(ask(en), /any command that names a secret file/);
    assert.match(ask(en), /cannot give Allow like this or Allow everything/);
    assert.match(ask(en), /Only the main window of the IDE on your computer can answer/);
    assert.match(ask(en), /as loose as Bypass for a command nobody can read/);
    assert.match(ask(en), /Best effort/);
    assert.match(ask(hu), /minden módban tiltva maradnak, bármit válaszolsz/);
    assert.match(ask(hu), /olyan laza, mint a Bypass/);
    assert.match(ask(hu), /Legjobb szándék szerint/);
    for (const t of [en, hu]) assert.doesNotMatch(textOf({ n: t.whatsNew, tr: t.trust }), /always allow|Always allow|mindig engedélyez|Mindig engedélyez/);
  });

  it('says where the pictures of an agent are kept and what a tick in the task list means', () => {
    const item = (t, id) => textOf(t.whatsNew.items.find((f) => f.id === id));
    assert.match(item(en, 'picture-storage'), /No agent can read that folder, in no mode/);
    assert.match(item(en, 'picture-storage'), /The model provider receives a picture when the agent looks at it, as before/);
    assert.match(item(en, 'picture-storage'), /A paired phone and a shared run get no pictures/);
    assert.match(item(en, 'task-list'), /A tick means that the agent says it is done/);
    assert.match(item(hu, 'picture-storage'), /egyetlen ügynök sem olvashatja, semmilyen módban/);
    assert.match(item(hu, 'picture-storage'), /A modell szolgáltatója akkor kapja meg a képet/);
    assert.match(item(hu, 'task-list'), /az ügynök szerint kész/);
  });

  it('says what Chrome and the SDK install do, and what they do not do without a click', () => {
    const item = (t, id) => textOf(release(t, 'new-117').items.find((f) => f.id === id));
    assert.match(item(en, 'less-blocking'), /real key file stays refused in every mode/);
    assert.match(item(en, 'less-blocking'), /still refused, never let through/);
    assert.match(item(en, 'less-blocking'), /The IDE cannot lift that refusal/);
    assert.match(item(en, 'own-chrome'), /Off by default: Settings, Computer use/);
    assert.match(item(en, 'own-chrome'), /goes to the model provider/);
    assert.match(item(en, 'own-chrome'), /ask every time, in Bypass too/);
    assert.match(item(en, 'sdk-setup'), /Nothing is downloaded before your second click/);
    assert.match(item(en, 'sdk-setup'), /does not ship inside the app/);
    assert.match(item(hu, 'own-chrome'), /Alapból ki van kapcsolva/);
    assert.match(item(hu, 'own-chrome'), /eljut a modell szolgáltatójához/);
    assert.match(item(hu, 'sdk-setup'), /A második kattintásod előtt semmi sem töltődik le/);
  });

  it('says plainly what is off by default and what is not built yet (Loops, Servers)', () => {
    const item = (t, id) => textOf(release(t, 'new-116').items.find((f) => f.id === id));
    assert.match(item(en, 'loops'), /off until you switch it on in Settings, Loops/);
    assert.match(item(en, 'loops'), /“AI review” approval mode does not exist yet/);
    assert.match(item(en, 'loops'), /a step set to a server or a sandbox is refused/);
    assert.match(item(en, 'loops'), /do not run at the same time yet/);
    assert.match(item(en, 'loops'), /not yet inside the Loops window/);
    assert.match(item(en, 'remote-servers'), /Not built yet: a terminal on a server, server jobs and a Docker sandbox/);
    assert.match(item(en, 'remote-servers'), /Servers console is off by default/);
    assert.match(item(hu, 'loops'), /„MI-átnézés” jóváhagyási mód még nem létezik/);
    assert.match(item(hu, 'remote-servers'), /Még nincs meg: a szerveren futó terminál, a szerveri feladatok és a Docker sandbox/);
    for (const t of [en, hu]) assert.doesNotMatch(textOf(t.whatsNew), /Windows and Linux (builds|installers) (are|now)|Linux build|Windows build/i);
  });
});
