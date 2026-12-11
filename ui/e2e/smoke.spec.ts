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
const STATES = [
  { name: 'pr-101', hash: '#pr=101&nolive&noanim', label: /#101 Add an order cache/ },
  { name: 'commit-4', hash: '#pr=102&c=4&mode=commit&nolive&noanim', label: /^[0-9a-f]{10} / },
  { name: 'whole', hash: '#whole&nolive&noanim', label: /./ },
  { name: 'whole-classes', hash: '#whole&lod=classes&nolive&noanim', label: /./ },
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
    page.on('console', m => { if (m.type() === 'error') errors.push(m.text()); });
    page.on('pageerror', e => errors.push(e.message));
    await page.setViewportSize({ width: 1600, height: 1000 });
    await page.goto(base + s.hash);
    await expect(page.locator('#canvas').locator('.cls, .pkg, .module').first()).toBeVisible();
    await expect(page.locator('#prs .seg')).toHaveCount(3);
    await expect(page.locator('#prs .tick')).toHaveCount(6);
    await expect(page.locator('#summary .label')).toHaveText(s.label);
    // No flows and no proposals in this timeline: their controls stay hidden.
    await expect(page.locator('#view')).toBeHidden();
    await expect(page.locator('#flowview')).toBeHidden();
    await expect(page.locator('#plan')).toBeHidden();
    await expect(page.locator('#pane2')).toBeHidden();
    await page.screenshot({ path: path.join(shotsDir, s.name + '.png') });
    expect(errors).toEqual([]);
  });
}
