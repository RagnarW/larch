// Contract tests for the CLI and the HTTP API on scenario repositories.
// Run: node --test tests/contract/   (needs target/release/larch; ./check.sh builds it)
import { describe, test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { build, cg, git, write, halfDone } from '../scenarios/build.mjs';
import { startServer, freePort } from '../scenarios/server.mjs';

let root, dirs, cache;
const servers = [];
async function serve(name, options = {}) {
  const s = await startServer(dirs[name], { cache, ...options });
  servers.push(s);
  return s;
}

before(() => {
  root = mkdtempSync(join(tmpdir(), 'cg-contract-'));
  cache = join(root, 'cache');
  dirs = build(join(root, 'repos'), ['clean', 'clean:second', 'clean:dead', 'new-branch', 'local-commits', 'flow',
    'proposals', 'proposals:etag', 'proposals:edge', 'proposals:compare']);
});
after(async () => {
  await Promise.all(servers.map(s => s.stop()));
  rmSync(root, { recursive: true, force: true });
});

// Each test has its own scenario repository, so the tests run at the same time.
describe('contract', { concurrency: 4 }, () => {
test('a clean branch at its base has one position and an empty whole selection', async () => {
  const s = await serve('clean');
  const t = await s.timeline();
  assert.equal(t.positions.length, 1);
  assert.ok(t.selections.whole, 'the whole selection exists (an empty timeline crashed the UI)');
  assert.equal(t.sync.branch, 'dev');
  await s.ticks(2);
  // The page is never cached, and the status names the UI build it serves, so an open tab can see a new build.
  const page = await s.get('/');
  assert.equal(page.headers.get('cache-control'), 'no-cache');
  const script = (await page.text()).match(/assets\/(index-[^"/]+\.js)/)[1];
  assert.equal((await s.status()).ui, script);
  assert.match((await s.get('/assets/' + script)).headers.get('cache-control'), /immutable/);
  await s.stop();
});

test('a new branch with no commits has one position and a whole selection', async () => {
  const s = await serve('new-branch');
  const t = await s.timeline();
  assert.equal(t.positions.length, 1);
  assert.ok(t.selections.whole);
  await s.stop();
});

test('local commits make a local segment with one step for each commit', async () => {
  const s = await serve('local-commits');
  const t = await s.timeline();
  assert.deepEqual(t.positions.map(p => p.kind), ['base', 'local', 'local']);
  assert.equal(t.prs.length, 1);
  assert.equal(t.prs[0].kind, 'local');
  const whole = t.selections.whole;
  assert.ok(whole);
  const added = t.changes.filter(c => c.kind === 'ADDED').map(c => t.types[c.type].fqn);
  assert.deepEqual(added, ['org.example.core.Cache']);
  await s.stop();
});

test('serve from a subfolder serves the whole working tree, with its flows', async () => {
  const s = await serve('flow', { noRepo: true, cwd: join(dirs.flow, 'core/src/main') });
  const t = await s.timeline();
  assert.equal(t.flows.length, 1, 'the flow in <top>/.larch/flows is found');
  assert.equal(t.flows[0].flow.id, 'read-path');
  await s.stop();
});

test('the proposal list: bound first, then existing branches, then the rest', async () => {
  const s = await serve('proposals');
  const t = await s.timeline();
  assert.deepEqual(t.proposals.map(p => [p.name, p.bound, p.branchExists]),
    [['p', true, true], ['q', false, true], ['r', false, false]]);
  assert.equal(t.proposal.name, 'p');
  assert.equal(t.proposal.bound, true);
  assert.deepEqual(t.positions.map(p => p.kind), ['base'], 'the branch timeline has no plan position; a plan opens on demand');
  await s.stop();
});

test('GET /api/proposal: on demand, ETag and 304, 404 for an unknown name', async () => {
  const s = await serve('proposals:etag');
  let r = await s.get('/api/proposal?name=q');
  assert.equal(r.status, 200);
  const etag = r.headers.get('etag');
  assert.match(etag, /^"[0-9a-f]{16}"$/);
  const q = await r.json();
  assert.deepEqual(q.positions.map(p => p.kind), ['base', 'proposal']);
  assert.equal(q.proposal.bound, false);
  assert.deepEqual(q.proposal.compare, {});
  assert.equal(q.proposals, undefined);
  const removed = q.changes.filter(c => c.kind === 'REMOVED').map(c => q.types[c.type].fqn);
  assert.deepEqual(removed, ['org.example.core.Writer'], 'the planned removal is drawn on the base');

  r = await s.get('/api/proposal?name=q', { headers: { 'If-None-Match': etag } });
  assert.equal(r.status, 304);

  for (const bad of ['nothing', '..%2Fp', '']) {
    r = await s.get('/api/proposal?name=' + bad);
    assert.equal(r.status, 404, `name "${bad}"`);
  }

  // A new version changes the stamp: the same If-None-Match now gets the new plan.
  const file = join(root, 'q2.json');
  writeFileSync(file, JSON.stringify({ title: 'Remove the writer and the reader', base: git(dirs['proposals:etag'], 'rev-parse', '--short=12', 'HEAD'),
    branch: 'feat/q', summary: 'v2.', items: [{ id: 'r1', op: 'remove', type: 'org.example.core.Writer' },
      { id: 'r2', op: 'remove', type: 'org.example.core.Reader' }] }));
  assert.equal(cg(dirs['proposals:etag'], 'proposal', 'save', '--file', file, '--note', 'second', '--name', 'q').code, 0);
  r = await s.get('/api/proposal?name=q', { headers: { 'If-None-Match': etag } });
  assert.equal(r.status, 200);
  assert.notEqual(r.headers.get('etag'), etag);
  assert.equal((await r.json()).proposal.counted, 2);
  await s.stop();
});

test('GET /api/proposal: a planned edge between two classes that the plan does not change is drawn', async () => {
  const s = await serve('proposals:edge');
  const dir = dirs['proposals:edge'];
  const file = join(root, 'edge.json');
  writeFileSync(file, JSON.stringify({ title: 'Let the app write', base: git(dir, 'rev-parse', '--short=12', 'HEAD'),
    branch: 'feat/e', summary: 'One edge.', items: [{ id: 'e1', op: 'edge', from: 'org.example.app.App',
      to: 'org.example.core.Writer', kind: 'uses' }] }));
  assert.equal(cg(dir, 'proposal', 'save', '--file', file, '--note', 'first', '--name', 'e').code, 0);
  const q = await (await s.get('/api/proposal?name=e')).json();
  const fqn = i => q.types[i].fqn;
  const edge = q.edges.find(e => fqn(e.source) === 'org.example.app.App' && fqn(e.target) === 'org.example.core.Writer');
  assert.ok(edge, 'the planned edge is in the plan timeline');
  assert.deepEqual(edge.intervals.map(i => [i.from, i.to]), [[1, undefined]], 'the edge starts at the plan position');
  await s.stop();
});

test('a second serve on the same working tree reports the running server and exits 0', async () => {
  const s = await serve('clean:second');
  const r = cg(dirs['clean:second'], 'serve', '--no-open');
  assert.equal(r.code, 0);
  assert.match(r.out, new RegExp(`already serves .* at http://(localhost|127\\.0\\.0\\.1):${s.port}/`));
  await s.stop();
});

test('a server file left by a dead server does not stop a new serve', async () => {
  const dir = join(dirs['clean:dead'], '.git/larch');
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'server.json'), JSON.stringify({ port: await freePort(), pid: 999999, repo: dirs['clean:dead'],
    started: '2026-01-01T00:00:00Z' }));
  const s = await serve('clean:dead');
  assert.equal((await s.timeline()).positions.length, 1);
  await s.stop();
});

test('flow check: exit 0 for a good flow, 1 for an anchor that does not resolve', () => {
  const head = git(dirs.flow, 'rev-parse', 'HEAD');
  const file = join(dirs.flow, '.larch/flows/read-path.json');
  let r = cg(dirs.flow, 'flow', 'check', '--repo', dirs.flow, '--file', file, '--at', head);
  assert.equal(r.code, 0, r.err);
  const bad = join(root, 'bad-flow.json');
  write(root, 'bad-flow.json', JSON.stringify({
    id: 'bad', title: 'Bad', checkedAt: head, paths: [{ id: 'main', label: 'Main', default: true }],
    lanes: [{ id: 'l', name: 'L', kind: 'layer' }],
    steps: [{ id: 's', number: 1, title: 'S', lane: 'l', kind: 'step', description: 'S.',
      anchors: [{ fqn: 'org.example.Missing', role: 'primary' }] }], handoffs: [] }));
  r = cg(dirs.flow, 'flow', 'check', '--repo', dirs.flow, '--file', bad, '--at', head);
  assert.equal(r.code, 1);
  assert.match(r.out + r.err, /org\.example\.Missing/);
  // A field that is null is a problem to report, not a crash.
  write(root, 'null-flow.json', JSON.stringify({
    id: 'nulls', title: null, checkedAt: head, paths: null, lanes: [{ id: 'l', name: 'L', kind: null }],
    steps: [{ id: 's', number: 1, title: 'S', lane: 'l', kind: null, description: null,
      anchors: [{ fqn: 'org.example.core.Store', role: null }] }], handoffs: [{ from: 's', to: 's', kind: null }] }));
  r = cg(dirs.flow, 'flow', 'check', '--repo', dirs.flow, '--file', join(root, 'null-flow.json'), '--at', head);
  assert.equal(r.code, 1, r.err);
  for (const problem of [/lane l: unknown kind/, /step 1 \(s\): unknown kind/, /anchor org\.example\.core\.Store has unknown role/,
    /hand-off s -> s: unknown kind/]) {
    assert.match(r.err, problem);
  }
  assert.doesNotMatch(r.err, /Exception/);
});

test('proposal save: exit 1 with a message for a bad file', () => {
  write(root, 'bad-proposal.json', JSON.stringify({ title: 'Bad', base: 'HEAD', branch: 'x', items: [{ id: 'e', op: 'edge' }] }));
  const r = cg(dirs.proposals, 'proposal', 'save', '--file', join(root, 'bad-proposal.json'), '--note', 'n', '--name', 'bad');
  assert.equal(r.code, 1);
  assert.match(r.err, /lacks the field/);
});

  test('the compare links each change that is not planned to the item it follows from', async () => {
    const repo = dirs['proposals:compare'];
    halfDone(repo);
    const s = await serve('proposals:compare', { quietMs: 600_000 });
    const t = await s.until(async () => { const x = await s.timeline(); return x.positions.length === 2 && x; }, 'the live step');
    const whole = t.proposal.compare.whole;
    assert.deepEqual(whole.asPlanned, ['a1']);
    assert.deepEqual(whole.notDone, ['e1']);
    const fqn = id => t.types[id].fqn;
    const rows = whole.notPlanned.types.map((id, i) => [fqn(id), whole.notPlanned.links[i]
      && { item: whole.notPlanned.links[i].item, type: fqn(whole.notPlanned.links[i].type), out: whole.notPlanned.links[i].out }]);
    assert.deepEqual(rows, [['org.example.app.Banner', null],
      ['org.example.core.CacheStats', { item: 'a1', type: 'org.example.core.Cache', out: true }]]);

    const r = cg(repo, 'proposal', 'check', '--name', 'p');
    assert.equal(r.code, 0, r.err);
    assert.match(r.out, /type org\.example\.app\.Banner {2}\(not connected to the plan\)/);
    assert.match(r.out, /type org\.example\.core\.CacheStats {2}\(follows from a1: uses org\.example\.core\.Cache\)/);
    await s.stop();
  });
});
