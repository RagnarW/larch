// Stack discovery through a fake gh. The fake gh (tests/scenarios/fake-gh) prints
// the open PRs of the stack scenario from a file; the binary finds the stack from one PR, fetches the heads it lacks
// (also heads named like a git option or refspec), and indexes it. A PR from a fork is a stack of one. It does not walk through
// the default branch or a protected branch. A running server picks up a new head on a refresh, or marks the data stale
// when auto-refresh is off. On a sibling branch its polls build nothing. The sync state follows local commits.
// Black-box: git, the fake gh on PATH, and the binary (LARCH_BIN).
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { BIN, FAKE_GH, build, cacheEnv, git, gitEnv, javaFile, stackPrs, write } from '../scenarios/build.mjs';
import { startServer } from '../scenarios/server.mjs';

const run = promisify(execFile);
let root, work, ghDir, cache;
before(() => {
  root = mkdtempSync(join(tmpdir(), 'cg-stack-'));
  cache = join(root, 'cache');
  ghDir = join(root, 'gh');
  mkdirSync(ghDir);
  work = build(join(root, 'repos'), ['stack']).stack;
  writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify(stackPrs(work)));
});
after(() => rmSync(root, { recursive: true, force: true }));

const env = (extra = {}) => gitEnv({ PATH: `${FAKE_GH}:${process.env.PATH}`, FAKE_GH_DIR: ghDir,
  FAKE_GH_REPO: 'test/stack', ...cacheEnv(cache), ...extra });

/** Runs the binary. Returns { code, out, err }. */
async function cg(args, extra) {
  try {
    const { stdout, stderr } = await run(BIN, args, { env: env(extra), maxBuffer: 1 << 26 });
    return { code: 0, out: stdout, err: stderr };
  } catch (e) {
    return { code: e.code ?? 1, out: String(e.stdout ?? ''), err: String(e.stderr ?? '') };
  }
}

const fqn = (t, id) => t.types[id].fqn;
const events = t => t.changes.map(c => `${c.pos} ${fqn(t, c.type)} ${c.kind}`).sort();

test('index --pr finds the stack, follows the first sibling, skips a fork, and fetches missing heads', async () => {
  const prs = stackPrs(work);
  const head = n => prs.find(p => p.number === n).headRefOid;
  const out = join(root, 'index.json');
  const r = await cg(['index', '--repo', work, '--pr', '12', '--out', out]);
  assert.equal(r.code, 0, r.err);
  const t = JSON.parse(readFileSync(out, 'utf8'));
  assert.deepEqual(t.key.prs, [11, 12, 13]);
  assert.deepEqual(t.key.headOids, [head(11), head(12), head(13)]);
  assert.equal(t.key.repo, 'test/stack');
  assert.deepEqual(t.warnings, ['PR #12 has 2 PRs stacked on it (siblings); following #13']);
  assert.deepEqual(t.prs.map(p => [p.number, p.description, p.url]), [11, 12, 13].map(n =>
    [n, `The body of #${n}.`, `https://github.com/test/stack/pull/${n}`]));
  assert.deepEqual(t.positions.map(p => p.subject), ['Base code', 'Add a cache', 'The service uses the cache',
    'Index the store']);
  assert.deepEqual(events(t), ['1 org.example.core.Cache ADDED', '2 org.example.app.Service SIG',
    '3 org.example.core.Index ADDED']);
  // The head of #13 was only on origin; the index fetched it.
  assert.equal(git(work, 'cat-file', '-t', head(13)), 'commit');
});

test('index --pr fails with a message for a PR that is not open', async () => {
  const r = await cg(['index', '--repo', work, '--pr', '99', '--out', join(root, 'none.json')]);
  assert.notEqual(r.code, 0);
  assert.match(r.err, /PR #99 is not an open PR in test\/stack/);
});

test('index --pr fails with the message of gh when gh fails', async () => {
  const r = await cg(['index', '--repo', work, '--pr', '12', '--out', join(root, 'none.json')], { FAKE_GH_FAIL: '1' });
  assert.notEqual(r.code, 0);
  assert.match(r.err, /fake gh: failing on purpose/);
});

test('index --pr of a PR from a fork is a stack of one: #12 is on feat/a of this repository, not of the fork', async () => {
  const out = join(root, 'fork.json');
  const r = await cg(['index', '--repo', work, '--pr', '15', '--out', out]);
  assert.equal(r.code, 0, r.err);
  assert.deepEqual(JSON.parse(readFileSync(out, 'utf8')).key.prs, [15]);
});

/**
 * Pushes a new commit on branch `ref` (a full ref name, so a test can push names that git refuses for a branch) from a
 * new clone at `from`. The commit adds class `fqn`. Returns the SHA.
 */
function pushCommit(name, from, ref, fqn) {
  const other = join(root, name);
  execFileSync('git', ['clone', '-q', git(work, 'remote', 'get-url', 'origin'), other], { env: gitEnv() });
  git(other, 'switch', '-q', '--detach', from);
  write(other, ...javaFile('core', fqn, 'public class $ { }'));
  git(other, 'add', '.');
  git(other, 'commit', '-q', '-m', `Add ${fqn.split('.').at(-1)}`);
  git(other, 'push', '-q', 'origin', `HEAD:${ref}`);
  return git(other, 'rev-parse', 'HEAD');
}

/** Runs body with these PRs added to the open PRs of the stack, and these protected branches. Then puts them back. */
async function withPrs(extra, protectedBranches, body) {
  writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify([...stackPrs(work), ...extra]));
  writeFileSync(join(ghDir, 'protected.json'), JSON.stringify(protectedBranches));
  try {
    await body();
  } finally {
    writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify(stackPrs(work)));
    rmSync(join(ghDir, 'protected.json'), { force: true });
  }
}

/** Indexes the stack of PR n. Returns the timeline. */
async function indexPr(n) {
  const out = join(root, `index-${n}.json`);
  const r = await cg(['index', '--repo', work, '--pr', String(n), '--out', out]);
  assert.equal(r.code, 0, r.err);
  return JSON.parse(readFileSync(out, 'utf8'));
}

test('index --pr does not walk through the default branch or a protected branch', async () => {
  // release is protected. #31 goes from dev (the default branch of origin) into release, #41 merges release into dev,
  // and #40 is a fix on release. None of them is part of another stack.
  const dev = git(work, 'rev-parse', 'origin/dev');
  git(work, 'push', '-q', 'origin', `${dev}:refs/heads/release`);
  const hot = pushCommit('other-hot', dev, 'refs/heads/feat/hot', 'org.example.core.Hotfix');
  const pr = (number, head, headOid, base) => ({ number, title: `PR ${number}`, headRefName: head, headRefOid: headOid,
    baseRefName: base, baseRefOid: dev, state: 'OPEN', isCrossRepository: false, body: '' });
  await withPrs([pr(31, 'dev', dev, 'release'), pr(41, 'release', dev, 'dev'), pr(40, 'feat/hot', hot, 'release')],
    ['release'], async () => {
      const t = await indexPr(12);
      assert.deepEqual(t.key.prs, [11, 12, 13]);
      assert.deepEqual(t.warnings, ['PR #12 has 2 PRs stacked on it (siblings); following #13']);
      assert.deepEqual((await indexPr(31)).key.prs, [31], 'the walk up stops at dev');
      assert.deepEqual((await indexPr(40)).key.prs, [40], 'the walk down stops at release');

      // A clone without origin/HEAD asks gh for the default branch.
      git(work, 'remote', 'set-head', 'origin', '--delete');
      writeFileSync(join(ghDir, 'default-branch'), 'dev');
      try {
        assert.deepEqual((await indexPr(12)).key.prs, [11, 12, 13]);
      } finally {
        rmSync(join(ghDir, 'default-branch'));
        git(work, 'remote', 'set-head', 'origin', 'dev');
      }
    });
});

test('index --pr fetches head branches whose names git could read as an option or a refspec', async () => {
  // Git refuses to make such branches, but a push can. #30 has head "--depth=1" on dev, #34 has head "+x" on #30.
  const dev = git(work, 'rev-parse', 'origin/dev');
  const dash = pushCommit('other-dash', dev, 'refs/heads/--depth=1', 'org.example.core.Limit');
  const plus = pushCommit('other-plus', dash, 'refs/heads/+x', 'org.example.core.Quota');
  const pr = (number, head, headOid, base, baseOid) => ({ number, title: `PR ${number}`, headRefName: head,
    headRefOid: headOid, baseRefName: base, baseRefOid: baseOid, state: 'OPEN', isCrossRepository: false, body: '' });
  await withPrs([pr(30, '--depth=1', dash, 'dev', dev), pr(34, '+x', plus, '--depth=1', dash)], [], async () => {
    assert.deepEqual((await indexPr(34)).key.headOids, [dash, plus]);
    assert.equal(git(work, 'rev-parse', '--is-shallow-repository'), 'false', 'the clone is still whole');
  });
});

test('serve finds the PR of the checked-out branch, and a refresh picks up a new head', async () => {
  const s = await startServer(work, { cache, env: { FAKE_GH_DIR: ghDir, FAKE_GH_REPO: 'test/stack' } });
  try {
    let t = await s.timeline();
    assert.deepEqual(t.key.prs, [11, 12, 13]);
    assert.equal(t.sync.branch, 'feat/b');
    assert.equal(t.sync.onPr, 12);

    // A new commit on feat/c, pushed from another clone, and gh now reports the new head.
    const other = join(root, 'other');
    execFileSync('git', ['clone', '-q', '-b', 'feat/c', git(work, 'remote', 'get-url', 'origin'), other],
      { env: gitEnv() });
    write(other, ...javaFile('core', 'org.example.core.Index', 'public class $ { Store store; Cache cache; int size; }'));
    git(other, 'commit', '-q', '-am', 'Count the index');
    git(other, 'push', '-q', 'origin', 'feat/c');
    writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify(stackPrs(work)));
    const newHead = git(other, 'rev-parse', 'HEAD');

    const r = await s.get('/api/refresh', { method: 'POST' });
    assert.equal(r.status, 202);
    t = await s.until(async () => { const x = await s.timeline(); return x.key.headOids[2] === newHead && x; },
      'the new head of #13');
    assert.equal(t.positions.at(-1).subject, 'Count the index');
    assert.equal(t.prs.find(p => p.number === 13).lastPos, t.positions.length - 1);
  } finally {
    await s.stop();
    writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify(stackPrs(work)));
  }
});

test('with auto-refresh off, a new head on GitHub sends stale and keeps the data until a refresh', async () => {
  // A poll of gh every second.
  const s = await startServer(work, { cache, interval: 1, env: { FAKE_GH_DIR: ghDir, FAKE_GH_REPO: 'test/stack' } });
  const stream = await s.events();
  try {
    const old = (await s.timeline()).key;
    const r = await s.get('/api/autorefresh', { method: 'POST', body: 'false' });
    assert.equal((await r.json()).autoRefresh, false);

    const other = join(root, 'other-stale');
    execFileSync('git', ['clone', '-q', '-b', 'feat/c', git(work, 'remote', 'get-url', 'origin'), other],
      { env: gitEnv() });
    write(other, ...javaFile('core', 'org.example.core.Index', 'public class $ { Store store; Cache cache; long size; }'));
    git(other, 'commit', '-q', '-am', 'Widen the count');
    git(other, 'push', '-q', 'origin', 'feat/c');
    const newHead = git(other, 'rev-parse', 'HEAD');
    stream.clear();
    writeFileSync(join(ghDir, 'pr-list.json'), JSON.stringify(stackPrs(work)));

    const stale = await stream.next('stale', 'the stale event');
    assert.equal(stale.stale, true);
    assert.equal((await s.status()).stale, true);
    assert.deepEqual((await s.timeline()).key, old, 'no refresh while auto-refresh is off');

    stream.clear();
    assert.equal((await s.get('/api/refresh', { method: 'POST' })).status, 202);
    await stream.next('status', 'the end of the refresh', x => !x.indexing && !x.stale);
    assert.equal((await s.timeline()).key.headOids[2], newHead);
  } finally {
    await stream.close();
    await s.stop();
  }
});

test('on a sibling branch, the check on GitHub finds the same stack and builds nothing', async () => {
  // feat/s (#10) is a sibling of feat/c (#13) on feat/b. The stack of #10 is #11, #12, #10. A check that starts from
  // the bottom PR (#11) follows the first sibling and finds #11, #12, #13: the server would build at each check.
  git(work, 'fetch', '-q', 'origin', 'feat/s');
  git(work, 'switch', '-q', '-c', 'feat/s', 'FETCH_HEAD');
  const s = await startServer(work, { cache, interval: 1, env: { FAKE_GH_DIR: ghDir, FAKE_GH_REPO: 'test/stack' } });
  try {
    const built = await s.timeline();
    assert.deepEqual(built.key.prs, [11, 12, 10]);
    let last = (await s.status()).lastCheck;
    for (let n = 0; n < 3; n++) {
      last = await s.until(async () => { const c = (await s.status()).lastCheck; return c && c !== last && c; },
        `check ${n} on GitHub`);
    }
    const status = await s.status();
    assert.equal(status.problem ?? null, null);
    assert.equal(status.stale, false);
    assert.equal((await s.timeline()).generatedAt, built.generatedAt, 'no build after the checks');
  } finally {
    await s.stop();
    git(work, 'switch', '-q', 'feat/b');
    git(work, 'branch', '-q', '-D', 'feat/s');
  }
});

test('the sync state compares the checkout with the top PR: same, ahead, behind, diverged', async () => {
  git(work, 'fetch', '-q', 'origin', 'feat/c');
  git(work, 'switch', '-q', '-c', 'feat/c', 'FETCH_HEAD');
  const s = await startServer(work, { cache, env: { FAKE_GH_DIR: ghDir, FAKE_GH_REPO: 'test/stack' } });
  const sync = async (state, what) => s.until(async () => {
    const x = (await s.timeline()).sync;
    return x.state === state && x;
  }, what);
  const commit = (fqn, message) => {
    write(work, ...javaFile('core', fqn, 'public class $ { }'));
    git(work, 'add', '.');
    git(work, 'commit', '-q', '-m', message);
  };
  try {
    let x = await sync('same', 'the same head as #13');
    assert.equal(x.onPr, 13);
    assert.equal(x.tail, true);

    commit('org.example.core.Meter', 'Add a meter');
    x = await sync('ahead', 'one local commit');
    assert.deepEqual([x.ahead, x.behind, x.tail], [1, 0, true]);
    assert.equal((await s.timeline()).positions.at(-1).subject, 'Add a meter');

    git(work, 'reset', '-q', '--hard', 'HEAD~2');
    x = await sync('behind', 'one commit behind #13');
    assert.deepEqual([x.ahead, x.behind, x.tail], [0, 1, false]);
    assert.equal(x.note, 'Branch feat/c is 1 commit(s) behind #13 on GitHub. Pull to see local changes here.');

    commit('org.example.core.Gauge', 'Add a gauge');
    x = await sync('diverged', 'one local commit and one on GitHub');
    assert.deepEqual([x.ahead, x.behind, x.tail], [1, 1, false]);
  } finally {
    await s.stop();
    git(work, 'switch', '-q', '-f', 'feat/b');
    git(work, 'branch', '-q', '-D', 'feat/c');
  }
});
