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
