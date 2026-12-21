import { test, expect, type Page, type Route } from '@playwright/test';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
// @ts-expect-error plain JavaScript modules shared with the contract tests
import { build, cg, git, write, javaFile, halfDone } from '../../tests/scenarios/build.mjs';
// @ts-expect-error plain JavaScript modules shared with the contract tests
import { startServer } from '../../tests/scenarios/server.mjs';

// The UI on live servers over scenario repositories (tests/scenarios). Each test starts its own server; no test may
// raise a page error.
type Server = { url: string; port: number; stop(): Promise<void>; timeline(): Promise<any> };

let root = '';
let dirs: Record<string, string> = {};
let cache = '';
const servers: Server[] = [];

test.describe.configure({ mode: 'parallel' });

test.beforeAll(() => {
  root = mkdtempSync(path.join(tmpdir(), 'cg-ui-'));
  cache = path.join(root, 'cache');
});
test.afterAll(async () => {
  await Promise.all(servers.map(s => s.stop()));
  if (root) rmSync(root, { recursive: true, force: true });
});

/** Builds a copy of the scenario for this test and starts a server on it. */
async function serve(scenario: string, copy: string, options: Record<string, unknown> = {}): Promise<Server> {
  const name = `${scenario}:${copy}`;
  dirs = { ...dirs, ...build(path.join(root, 'repos'), [name]) };
  const s: Server = await startServer(dirs[name], { cache, ...options });
  servers.push(s);
  return s;
}

function watchErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', e => errors.push(e.message));
  return errors;
}

const info = (page: Page) => page.locator('#timeline-info');
const viewButton = (page: Page, view: string) => page.locator(`#view button[data-view="${view}"]`);

test('a clean branch shows an empty map, with no error', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('clean', 'ui');
  await page.goto(`${s.url}/#whole&open&nolive&noanim`);
  await expect(info(page)).toContainText('Whole branch');
  await expect(page.locator('#panel')).toContainText('0 changed classes');
  await expect(page.locator('#view')).toBeHidden();
  expect(errors).toEqual([]);
});

test('Map | Flow | Plan: the flow scenario shows Flow, not Plan', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('flow', 'ui');
  await page.goto(`${s.url}/#whole&nolive&noanim`);
  await expect(viewButton(page, 'flow')).toBeVisible();
  await expect(viewButton(page, 'plan')).toBeHidden();
  await viewButton(page, 'flow').click();
  await expect(page.locator('#flowview')).toBeVisible();
  expect(errors).toEqual([]);
});

test('Plan opens the proposal of the branch; the picker opens the others; Map goes back', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'ui');
  await page.goto(`${s.url}/#whole&nolive&noanim&noprefetch`);
  await expect(page.locator('#plan'), 'the Map has no plan controls').toBeHidden();
  await viewButton(page, 'plan').click();
  await expect(info(page)).toContainText('Plan v1 · Add a cache');
  await expect(page.locator('#t-compare'), 'the plan of the branch can be compared').toBeVisible();
  await expect(page.locator('#t-compare')).not.toBeChecked();
  const pick = page.locator('#plan-pick');
  await expect(pick.locator('option')).toHaveText(['Add a cache · this branch', 'Remove the writer · feat/q',
    'Move the reader · no branch']);

  await pick.selectOption('q');
  await expect(info(page)).toContainText('Plan v1 · Remove the writer');
  await expect(page.locator('#plan')).toContainText('Compare with the code on branch feat/q.');
  await expect(page.locator('#t-compare')).toBeHidden();
  expect(page.url()).toContain('proposal=q');

  await viewButton(page, 'map').click();
  await expect(info(page)).toContainText('Whole branch');
  expect(page.url()).not.toContain('proposal=');
  expect(errors).toEqual([]);
});

test('a direct link opens a proposal of another branch', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'link');
  await page.goto(`${s.url}/#plan&proposal=r&nolive&noanim&noprefetch`);
  await expect(info(page)).toContainText('Plan v1 · Move the reader');
  await expect(viewButton(page, 'plan')).toHaveClass(/cur/);
  expect(errors).toEqual([]);
});

test('after a server restart, the open page shows the new data', async ({ page }) => {
  const errors = watchErrors(page);
  let s = await serve('local-commits', 'restart');
  await page.goto(`${s.url}/#whole&noanim`);
  await expect(page.locator('#prs .tick')).toHaveCount(2);
  const repo = dirs['local-commits:restart'];
  const status = page.locator('#status-text');
  await expect(status).not.toContainText('Server not reachable');
  await s.stop();
  await expect(status, 'a stopped server shows in the header').toContainText('Server not reachable');
  await expect(page.locator('#refresh')).toBeDisabled();
  await expect(page.locator('#prs .tick'), 'the page keeps the last data').toHaveCount(2);
  write(repo, ...javaFile('core', 'org.example.core.Journal', 'public class $ { Store store; }'));
  git(repo, 'add', '.');
  git(repo, 'commit', '-q', '-m', 'Add a journal');
  s = await startServer(repo, { cache, port: s.port });
  servers.push(s);
  await expect(page.locator('#prs .tick')).toHaveCount(3, { timeout: 20_000 });
  await expect(status).not.toContainText('Server not reachable');
  await expect(page.locator('#refresh')).toBeEnabled();
  expect(errors).toEqual([]);
});

// ---------------------------------------------------------------- async: the UI never waits on the network

/** Holds each /api/proposal response until release() is called. Records the name and If-None-Match of each request. */
function holdProposals(page: Page) {
  const held: Route[] = [];
  const asked: { name: string | null; etag: string | null }[] = [];
  let open = false;
  void page.route('**/api/proposal*', async route => {
    asked.push({ name: new URL(route.request().url()).searchParams.get('name'),
      etag: route.request().headers()['if-none-match'] ?? null });
    if (open) await route.continue(); else held.push(route);
  });
  return {
    asked,
    release: async () => { open = true; for (const r of held.splice(0)) await r.continue(); },
  };
}

test('a slow plan: Plan shows at once with "Loading plan…", then the plan', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'slow');
  const hold = holdProposals(page);
  await page.goto(`${s.url}/#whole&nolive&noanim&noprefetch`);
  await viewButton(page, 'plan').click();
  await page.locator('#plan-pick').selectOption('q');
  await expect(viewButton(page, 'plan')).toHaveClass(/cur/);
  await expect(page.locator('#busy')).toHaveText('Loading plan…');
  await expect(page.locator('#busy')).toBeVisible();
  await hold.release();
  await expect(info(page)).toContainText('Remove the writer');
  await expect(page.locator('#busy')).toBeHidden();
  expect(errors).toEqual([]);
});

test('Map clicked while a plan loads wins over the late answer', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'race');
  const hold = holdProposals(page);
  await page.goto(`${s.url}/#whole&nolive&noanim&noprefetch`);
  await viewButton(page, 'plan').click();
  await page.locator('#plan-pick').selectOption('q');
  await viewButton(page, 'map').click();
  await hold.release();
  await page.waitForTimeout(500); // the late answer arrives; nothing may change
  await expect(viewButton(page, 'map')).toHaveClass(/cur/);
  await expect(info(page)).toContainText('Whole branch');
  await expect(page.locator('#busy')).toBeHidden();
  expect(errors).toEqual([]);
});

test('a plan opened again is checked with the server and comes from the cache', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'cache');
  const hold = holdProposals(page);
  await hold.release();
  await page.goto(`${s.url}/#whole&nolive&noanim&noprefetch`);
  await viewButton(page, 'plan').click();
  await page.locator('#plan-pick').selectOption('q');
  await expect(info(page)).toContainText('Remove the writer');
  await viewButton(page, 'map').click();
  await expect(info(page)).toContainText('Whole branch');
  const answer = page.waitForResponse(r => r.url().includes('/api/proposal'));
  await viewButton(page, 'plan').click();
  await page.locator('#plan-pick').selectOption('q');
  expect((await answer).status()).toBe(304);
  await expect(info(page)).toContainText('Remove the writer');
  const forQ = hold.asked.filter(a => a.name === 'q').map(a => a.etag);
  expect(forQ).toHaveLength(2);
  expect(forQ[0]).toBeNull();
  expect(forQ[1]).toMatch(/^"[0-9a-f]{16}"$/);
  expect(errors).toEqual([]);
});

test('switching Map and Plan many times shows the plan each time (no proposal for the branch)', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'toggle', { quietMs: 600_000 });
  git(dirs['proposals:toggle'], 'switch', '-q', 'dev');
  await expect.poll(async () => (await s.timeline()).sync.branch).toBe('dev');
  await page.goto(`${s.url}/#whole&noanim`);
  await expect(info(page)).toContainText('Whole branch');
  for (let i = 0; i < 3; i++) {
    await viewButton(page, 'plan').click();
    await expect(info(page), `Plan, round ${i + 1}`).toContainText('Plan v1');
    await expect(page.locator('#canvas .cls, #canvas .dot').first()).toBeVisible();
    await viewButton(page, 'map').click();
    await expect(info(page), `Map, round ${i + 1}`).toContainText('Whole branch');
  }
  expect(errors).toEqual([]);
});

test('on its branch, with the work done, Plan still shows the whole plan', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'done', { quietMs: 600_000 });
  const repo = dirs['proposals:done'];
  write(repo, ...javaFile('core', 'org.example.core.Cache', 'public class $ { }'));
  write(repo, ...javaFile('app', 'org.example.app.Service', 'public class $ { org.example.core.Store store; org.example.core.Cache cache; }'));
  await expect.poll(async () => (await s.timeline()).positions.length).toBe(2);
  await page.goto(`${s.url}/#whole&nolive&noanim&noprefetch`);
  await viewButton(page, 'plan').click();
  await expect(info(page)).toContainText('Plan v1 · Add a cache');
  await expect(page.locator('#panel')).toContainText('1 changed class');
  expect(errors).toEqual([]);
});

// ---------------------------------------------------------------- Compare with the code: the split view

/** The screen position of a class pill in a pane (canvas or canvas2), relative to its svg. */
async function pillAt(page: Page, svg: string, name: string) {
  const pill = page.locator(`#${svg} .cls`).filter({ has: page.locator('text', { hasText: new RegExp(`^${name}$`) }) });
  await expect(pill).toHaveCount(1);
  const [b, o] = await Promise.all([pill.boundingBox(), page.locator('#' + svg).boundingBox()]);
  return { x: Math.round(b!.x - o!.x), y: Math.round(b!.y - o!.y) };
}

test('Compare with the code: the plan and the code side by side, in one layout', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'split', { quietMs: 600_000 });
  const repo = dirs['proposals:split'];
  halfDone(repo);
  // Body changes the plan does not name: Writer (not connected) and Store (used by Service, which e1 changes).
  write(repo, ...javaFile('core', 'org.example.core.Writer', 'public class $ { int extra; }'));
  write(repo, ...javaFile('core', 'org.example.core.Store', 'public class $ { Reader reader; Writer writer; int n; }'));
  await expect.poll(async () => { const t = await s.timeline(); return t.changes.filter((c: any) => c.pos === 1).length; }).toBe(5);
  await page.goto(`${s.url}/#plan&proposal=p&lod=classes&nolive&noanim&noprefetch`);
  await expect(info(page)).toContainText('Plan v1 · Add a cache');
  await expect(page.locator('#pane2')).toBeHidden();
  await page.locator('#t-compare').check();
  await expect(page.locator('#pane2')).toBeVisible();
  expect(page.url()).toContain('compare');
  // One layout: a class on both sides is at the same place in each pane. Code that the plan does not name is only
  // on the right; context is on both sides.
  await expect(page.locator('#canvas2 .cls', { hasText: 'CacheStats' })).toHaveCount(1);
  await expect.poll(async () => JSON.stringify(await pillAt(page, 'canvas', 'Cache')))
    .toBe(JSON.stringify(await pillAt(page, 'canvas2', 'Cache')));
  await expect(page.locator('#canvas .cls', { hasText: 'CacheStats' })).toHaveCount(0);
  await expect(page.locator('#canvas .cls', { hasText: 'Banner' })).toHaveCount(0);
  for (const name of ['Reader', 'Store', 'Writer']) {
    await expect(page.locator('#canvas .cls', { hasText: name }), name).toHaveCount(1);
    await expect(page.locator('#canvas2 .cls', { hasText: name }), name).toHaveCount(1);
  }
  // The compare lists: the counts, then what is not connected to the plan, then what follows from it.
  const plan = page.locator('#plan');
  await expect(plan).toContainText('As planned 1 · Not done 1');
  await expect(plan.locator('.np-count')).toHaveText('2');
  await expect(plan).toContainText('Not connected to the plan (1)');
  await expect(plan).toContainText('Follows from the plan (1)');
  const text = (await plan.textContent())!.replace(/\s+/g, ' ');
  expect(text.indexOf('Not connected')).toBeLessThan(text.indexOf('Follows from'));
  await expect(plan.locator('li', { hasText: 'CacheStats' })).toContainText('uses Cache · a1');
  await expect(plan.locator('li', { hasText: 'Banner' })).not.toContainText('·');
  await expect(plan.locator('.ch-count')).toHaveText('2');
  const text2 = (await plan.textContent())!.replace(/\s+/g, ' ');
  expect(text2).toMatch(/Changed, not planned 2.*Not connected to the plan \(1\) ?Writer/);
  await expect(plan.locator('details.fold summary')).toHaveText('Follows from the plan (1)');
  await expect(plan.locator('details.fold li', { hasText: 'Store' })).toBeHidden();
  // A class of the list opens in the code pane.
  await plan.locator('li', { hasText: 'Banner' }).click();
  await expect(page.locator('#details .kicker')).toContainText('Code now');
  // Hover links the panes: Banner is not in the plan, so the plan pane dims.
  await page.locator('#canvas2 .cls', { hasText: 'Banner' }).hover();
  await expect(page.locator('#canvas')).toHaveClass(/hovering/);
  // A reload keeps the split view; unticking ends it.
  await page.reload();
  await expect(page.locator('#pane2')).toBeVisible();
  await expect(page.locator('#t-compare')).toBeChecked();
  await page.locator('#t-compare').uncheck();
  await expect(page.locator('#pane2')).toBeHidden();
  expect(page.url()).not.toContain('compare');
  expect(errors).toEqual([]);
});

test('the split view shows new code at once, and is not offered for a plan of another branch', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'split-live', { quietMs: 600_000 });
  const repo = dirs['proposals:split-live'];
  await page.goto(`${s.url}/#plan&proposal=p&compare&lod=classes&noanim&noprefetch`);
  await expect(page.locator('#pane2')).toBeVisible();
  write(repo, ...javaFile('core', 'org.example.core.Journal', 'public class $ { Store store; }'));
  await expect(page.locator('#canvas2 .cls', { hasText: 'Journal' })).toHaveCount(1, { timeout: 20_000 });
  await expect(page.locator('#canvas .cls', { hasText: 'Journal' })).toHaveCount(0);
  await page.locator('#plan-pick').selectOption('q');
  await expect(info(page)).toContainText('Remove the writer');
  await expect(page.locator('#t-compare')).toHaveCount(0);
  await expect(page.locator('#pane2')).toBeHidden();
  expect(page.url()).not.toContain('compare');
  await viewButton(page, 'map').click();
  await expect(page.locator('#pane2')).toBeHidden();
  expect(errors).toEqual([]);
});

test('a new version of the open plan shows at once', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'new-version');
  const repo = dirs['proposals:new-version'];
  await page.goto(`${s.url}/#plan&proposal=q&noanim&noprefetch`);
  await expect(info(page)).toContainText('Plan v1 · Remove the writer');
  const file = path.join(root, 'q-v2.json');
  writeFileSync(file, JSON.stringify({ title: 'Remove the writer and the reader', base: git(repo, 'rev-parse', '--short=12', 'HEAD'),
    branch: 'feat/q', summary: 'v2.', items: [{ id: 'r1', op: 'remove', type: 'org.example.core.Writer' },
      { id: 'r2', op: 'remove', type: 'org.example.core.Reader' }] }));
  expect(cg(repo, 'proposal', 'save', '--file', file, '--note', 'second', '--name', 'q').code).toBe(0);
  await expect(info(page), 'the page asks for the open plan again').toContainText('Plan v2 · Remove the writer and the reader',
    { timeout: 20_000 });
  expect(page.url()).toContain('proposal=q');
  expect(errors).toEqual([]);
});

test('each plan version is a step: the whole plan of a version, or its changes from the version before', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'versions');
  const repo = dirs['proposals:versions'];
  const file = path.join(root, 'versions-q-v2.json');
  writeFileSync(file, JSON.stringify({ title: 'Remove the writer and the reader', base: git(repo, 'rev-parse', '--short=12', 'HEAD'),
    branch: 'feat/q', summary: 'v2.', items: [{ id: 'r1', op: 'remove', type: 'org.example.core.Writer' },
      { id: 'r2', op: 'remove', type: 'org.example.core.Reader' }] }));
  expect(cg(repo, 'proposal', 'save', '--file', file, '--note', 'also the reader', '--name', 'q').code).toBe(0);
  const cls = (name: string) => page.locator('#canvas .cls', { hasText: name });

  await page.goto(`${s.url}/#plan&proposal=q&lod=classes&nolive&noanim&noprefetch`);
  await expect(info(page), 'the plan opens on the version that counts').toContainText('Plan v2 · Remove the writer and the reader');
  await expect(page.locator('#prs .plan .tick')).toHaveCount(2);
  await expect(cls('Writer')).toHaveCount(1);
  await expect(cls('Reader')).toHaveCount(1);

  await page.keyboard.press('ArrowLeft');
  await expect(info(page)).toContainText('Plan v1 · v2 counts');
  await expect(cls('Writer')).toHaveCount(1);
  await expect(cls('Reader'), 'v1 does not remove the reader').toHaveCount(0);
  expect(page.url()).toContain('v=1');

  await page.keyboard.press('ArrowRight');
  await page.locator('#mode button[data-mode="commit"]').click();
  await expect(info(page)).toContainText('Plan v2 · changes from v1');
  await expect(cls('Reader')).toHaveCount(1);
  await expect(cls('Writer'), 'v1 already removed the writer').toHaveCount(0);

  await page.locator('#plan li[data-version="1"]').click();
  await expect(info(page)).toContainText('Plan v1');
  await expect(page.locator('#plan')).toContainText('Version 1');
  await page.reload();
  await expect(info(page), 'the hash keeps the version').toContainText('Plan v1 · v2 counts');
  expect(errors).toEqual([]);
});

test('the first plan is fetched in the background, so the first click does not build it', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('proposals', 'prefetch');
  const fetched = page.waitForResponse(r => r.url().includes('/api/proposal?name=p') && r.status() === 200);
  await page.goto(`${s.url}/#whole&nolive&noanim`);
  await fetched; // the prefetch, with no click
  const statuses: number[] = [];
  page.on('response', r => { if (r.url().includes('/api/proposal')) statuses.push(r.status()); });
  await viewButton(page, 'plan').click();
  await expect(info(page)).toContainText('Plan v1 · Add a cache');
  expect(statuses).toEqual([304]);
  expect(errors).toEqual([]);
});

test('during the first build the page shows its steps, then the map', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('clean', 'first-build', { duringBuild: true, args: ['--start-delay-ms', '5000'] });
  await page.goto(`${s.url}/#whole&open&noanim`);
  const loading = page.locator('#loading');
  await expect(loading).toBeVisible();
  await expect(page.locator('#loading-title')).toHaveText('Building the map');
  await expect(page.locator('#loading-steps li.active')).toContainText('Waiting (a test)');
  await expect(page.locator('#loading-source')).not.toBeEmpty();
  await expect(page.locator('#loading-time')).toHaveText(/^\d+:\d\d$/);
  await expect(page.locator('#timeline')).toBeHidden();
  // The build ends: the map comes by itself.
  await expect(loading).toBeHidden({ timeout: 20_000 });
  await expect(info(page)).toContainText('Whole branch');
  expect(errors).toEqual([]);
});

test('a first build that fails shows its error in place of the map', async ({ page }) => {
  const errors = watchErrors(page);
  const s = await serve('clean', 'first-build-fails',
    { duringBuild: true, args: ['--start-delay-ms', '5000', '--base', 'no-such-branch'] });
  await page.goto(`${s.url}/#noanim`);
  await expect(page.locator('#loading-steps li.active')).toContainText('Waiting (a test)');
  await expect(page.locator('#loading-title')).toHaveText('The map could not be built', { timeout: 20_000 });
  await expect(page.locator('#loading-error')).toContainText('no-such-branch');
  await expect(page.locator('#loading-steps li.failed')).toHaveText('Comparing with no-such-branch');
  expect(errors).toEqual([]);
});
