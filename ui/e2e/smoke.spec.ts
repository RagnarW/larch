import { test, expect } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import { createInterface } from 'node:readline';
import path from 'node:path';

// Serves a stored timeline with `larch serve` and checks the main states of the UI. Each state saves a screenshot.
// Environment: LARCH_BIN (default target/release/larch; build it after `npm run build`, so that it embeds this UI),
// TIMELINE (default the shop timeline of the tests), SHOTS_DIR (default target/screenshots).
const root = path.resolve(import.meta.dirname, '../..');
const bin = path.resolve(process.env.LARCH_BIN ?? path.join(root, 'target/release/larch'));
const timeline = path.resolve(process.env.TIMELINE ?? path.join(root, 'tests/timeline/shop.timeline.json'));
const shotsDir = path.resolve(process.env.SHOTS_DIR ?? path.join(root, 'target/screenshots'));

// The shop stack: #101 at positions 1-2, #102 at 3-4, #103 at 5-6.
// No `nolive`: the page must find out by itself that a stored timeline has no live API. pkgs: the package names that
// the map shows (the short name, after the prefix org.example). `flow`: the state opens the Flow tab; #103 touches
// three steps of the place-order flow.
const STATES = [
  { name: 'pr-101', hash: '#pr=101&noanim', label: /#101 Add an order cache/, pkgs: ['core'] },
  { name: 'commit-4', hash: '#pr=102&c=4&mode=commit&noanim', label: /^[0-9a-f]{10} /, pkgs: [] },
  { name: 'whole', hash: '#whole&noanim', label: /./, pkgs: ['app', 'core', 'core.events', 'store', 'store.codec'] },
  { name: 'whole-classes', hash: '#whole&lod=classes&noanim', label: /./,
    pkgs: ['app', 'core', 'core.events', 'store', 'store.codec'] },
  { name: 'flow-place-order', hash: '#pr=103&view=flow&flow=place-order&noanim', label: /#103 Publish order events/,
    pkgs: [], flow: true },
];

let server: ChildProcess;
let base = '';

test.beforeAll(async () => {
  server = spawn(bin, ['serve', '--timeline', timeline, '--port', '0', '--no-open'], { stdio: ['ignore', 'pipe', 'inherit'] });
  const lines = createInterface({ input: server.stdout! });
  const line = await new Promise<string>((resolve, reject) => {
    lines.once('line', resolve);
    server.once('exit', code => reject(new Error(`larch serve exited with ${code}`)));
  });
  const match = line.match(/http:\/\/127\.0\.0\.1:\d+\//);
  if (!match) throw new Error(`no address in: ${line}`);
  base = match[0];
});

test.afterAll(() => {
  server?.kill();
});

for (const s of STATES) {
  test(s.name, async ({ page }) => {
    const errors: string[] = [];
    // The page asks /api/status to learn whether live updates come; on a stored timeline the 404 is the answer.
    page.on('console', m => {
      if (m.type() === 'error' && !m.location().url.endsWith('/api/status')) errors.push(m.text());
    });
    page.on('pageerror', e => errors.push(e.message));
    await page.setViewportSize({ width: 1600, height: 1000 });
    await page.goto(base + s.hash);
    if (s.flow) {
      await expect(page.locator('#flowview .flow-step').first()).toBeVisible();
      await expect(page.locator('#flowview .branch-mark').first()).toBeVisible();
    } else {
      await expect(page.locator('#canvas').locator('.cls, .pkg, .module').first()).toBeVisible();
      await expect(page.locator('#flowview')).toBeHidden();
      await expect(page.locator('.flow-step, .branch-mark')).toHaveCount(0);
    }
    await expect(page.locator('#prs .seg')).toHaveCount(3);
    await expect(page.locator('#prs .tick')).toHaveCount(6);
    await expect(page.locator('#summary .label')).toHaveText(s.label);
    // The timeline has a flow and a proposal, so the Map | Flow | Plan control shows. The Plan part of the panel
    // shows only in the Plan view.
    await expect(page.locator('#view')).toBeVisible();
    await expect(page.locator('#plan')).toBeHidden();
    await expect(page.locator('#pane2')).toBeHidden();
    // A stored timeline: no refresh controls, and no claim that the server cannot be reached.
    await expect(page.locator('#refresh')).toBeHidden();
    await expect(page.locator('.actions .switch')).toBeHidden();
    await expect(page.locator('#status-text')).toHaveText('');
    if (s.pkgs.length) {
      const names = await page.locator('#canvas .pkg-name').allTextContents();
      expect([...new Set(names)].sort()).toEqual(s.pkgs);
    }
    await page.screenshot({ path: path.join(shotsDir, s.name + '.png') });
    expect(errors).toEqual([]);
  });
}

test('the binary serves the licenses of the bundled packages', async ({ request }) => {
  const r = await request.get(base + 'THIRD-PARTY.txt');
  expect(r.status()).toBe(200);
  const text = await r.text();
  for (const name of ['elkjs', 'd3-selection', 'd3-zoom', 'Eclipse Public License']) expect(text).toContain(name);
});

// The Production | Tests control and the checkboxes of each view. #101 changes OrderCache and OrderService and their
// unit tests OrderCacheTest and OrderServiceTest; #102 changes no test.
test('the test view and the checkboxes of each view', async ({ page }) => {
  const errors: string[] = [];
  page.on('console', m => {
    if (m.type() === 'error' && !m.location().url.endsWith('/api/status')) errors.push(m.text());
  });
  page.on('pageerror', e => errors.push(e.message));
  await page.setViewportSize({ width: 1600, height: 1000 });
  const rows = () => page.locator('.controls label:visible');
  const expectRows = (want: string[]) =>
    expect.poll(async () => (await rows().allInnerTexts()).map(t => t.trim())).toEqual(want);
  const classes = async () => (await page.locator('#canvas .cls text').allTextContents()).sort();
  const pkgs = async () => [...new Set(await page.locator('#canvas .pkg-name').allTextContents())].sort();
  const hash = () => page.evaluate(() => location.hash);
  const cur = page.locator('#persp button.cur');

  // The production view: no Production classes checkbox, and the tests only with Test classes.
  await page.goto(base + '#pr=101&lod=classes&noanim');
  await expect(cur).toHaveText('Production');
  await expectRows(['Test classes', 'Context-only packages', 'Refactoring moves (none here)']);
  await expect(page.locator('#canvas .cls.test')).toHaveCount(0);
  await page.check('#t-test');
  await expect(page.locator('#canvas .cls.test')).toHaveCount(2);
  await expect.poll(pkgs).toEqual(['core']);
  await expect.poll(hash).toContain('tests=1');

  // The test view: its own checkboxes, the tests in their own box, and only the classes that they use.
  await page.click('#persp button[data-persp=tests]');
  await expect(cur).toHaveText('Tests');
  await expectRows(['Production classes', 'Unit tests (2)', 'Context-only packages', 'Refactoring moves (none here)']);
  await expect(page.locator('#canvas .cls')).toHaveCount(6);
  await expect.poll(classes).toEqual(['Clock', 'OrderCache', 'OrderCacheTest', 'OrderService', 'OrderServiceTest', 'Pricing']);
  await expect.poll(pkgs).toEqual(['core', 'core · tests']);
  await expect.poll(hash).toContain('persp=tests');
  await expect(page.locator('#summary')).not.toContainText('do not use directly');

  // Production classes off: a plain view of the tests.
  await page.uncheck('#t-prod');
  await expect(page.locator('#canvas .cls')).toHaveCount(2);
  await expect.poll(pkgs).toEqual(['core · tests']);
  await expect.poll(hash).toContain('prod=0');
  await page.check('#t-prod');

  // Unit tests off: both tests are unit tests, so the map is empty and the summary counts the hidden classes.
  await page.uncheck('#t-unit');
  await expect(page.locator('#canvas .cls')).toHaveCount(0);
  await expect(page.locator('#summary')).toContainText('2 changed production classes that these tests do not use directly (hidden)');
  await expect.poll(hash).toContain('unit=0');

  // A reload restores the view and its checkboxes from the hash.
  await page.reload();
  await expect(cur).toHaveText('Tests');
  await expect(page.locator('#t-unit')).not.toBeChecked();
  await expect(page.locator('#t-prod')).toBeChecked();
  await expect(page.locator('#canvas .cls')).toHaveCount(0);
  await page.check('#t-unit');
  await expect(page.locator('#canvas .cls')).toHaveCount(6);

  // Back to the production view: its own checkboxes, with Test classes still on after the reload. The test view
  // checkboxes are back at their defaults, so the hash has no key of the test view.
  await page.click('#persp button[data-persp=prod]');
  await expectRows(['Test classes', 'Context-only packages', 'Refactoring moves (none here)']);
  await expect(page.locator('#t-test')).toBeChecked();
  await expect.poll(pkgs).toEqual(['core']);
  const h = await hash();
  for (const k of ['persp=', 'prod=', 'unit=']) expect(h).not.toContain(k);

  // A PR without test changes: an empty test view, with all its changed classes counted, and no Unit tests count.
  await page.goto(base + '#pr=102&lod=classes&persp=tests&noanim');
  await expect(page.locator('#summary')).toContainText('5 changed production classes that these tests do not use directly (hidden)');
  await expect(page.locator('#canvas .cls, #canvas .pkg')).toHaveCount(0);
  await expect(rows()).toContainText(['Unit tests (none here)']);
  await expect(page.locator('#t-unit')).toBeDisabled();

  // The whole stack: two unit tests, and 9 changed production classes that they do not use.
  await page.goto(base + '#whole&persp=tests&noanim');
  await expect(page.locator('#summary')).toContainText('9 changed production classes');
  await page.screenshot({ path: path.join(shotsDir, 'whole-tests.png') });
  expect(errors).toEqual([]);
});

// The box of the tests of a package sits above it, and has its own name in the hash (suffix ~tests).
test('the test box sits above its package and has its own hash name', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.setViewportSize({ width: 1600, height: 1000 });
  const box = (label: string) => page.locator('#canvas .pkg').filter({ has: page.locator('.pkg-name', { hasText: new RegExp(`^${label}$`) }) });
  const hash = () => page.evaluate(() => location.hash);
  // A new hash on an open page is not a new load: start from a blank page each time.
  const load = async (h: string) => { await page.goto('about:blank'); await page.goto(base + h); };

  await load('#pr=101&persp=tests&lod=classes&noanim');
  await expect(box('core · tests')).toHaveCount(1);
  const tests = (await box('core · tests').boundingBox())!, prod = (await box('core').boundingBox())!;
  expect(tests.y + tests.height).toBeLessThanOrEqual(prod.y);

  // Open only the test box from the hash, and keep it so through a reload.
  await load('#pr=101&persp=tests&lod=packages&open=org.example.core~tests&noanim');
  await expect(box('core · tests')).toHaveClass(/\bopen\b/);
  await expect(box('core')).toHaveClass(/\bclosed\b/);
  await page.reload();
  await expect(box('core · tests')).toHaveClass(/\bopen\b/);
  await expect(box('core')).toHaveClass(/\bclosed\b/);
  await expect.poll(hash).toContain('open=org.example.core~tests&');

  // The name without the suffix opens only the production box, and is written once.
  await load('#pr=101&persp=tests&lod=packages&open=org.example.core&noanim');
  await expect(box('core')).toHaveClass(/\bopen\b/);
  await expect(box('core · tests')).toHaveClass(/\bclosed\b/);
  await page.reload();
  await expect(box('core')).toHaveClass(/\bopen\b/);
  await expect.poll(hash).toMatch(/open=org\.example\.core&/);

  // Closing one box by a click writes its own name.
  await load('#pr=101&persp=tests&lod=classes&noanim');
  await box('core · tests').locator('.toggle').click();
  await expect(box('core · tests')).toHaveClass(/\bclosed\b/);
  await expect(box('core')).toHaveClass(/\bopen\b/);
  await expect.poll(hash).toContain('closed=org.example.core~tests');
  expect(errors).toEqual([]);
});
