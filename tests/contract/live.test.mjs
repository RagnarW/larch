// The scripted live-mode test: edit, snapshot, commit and branch switch on a
// running server, checked in /api/timeline after each step. It waits on conditions, never on fixed sleeps.
// It also measures each update: the time from the action until /api/timeline shows it (the speed baseline). The
// times go to the test output, and with LARCH_TIMES=FILE also to FILE, one JSON line for each update.
// No test fails on a time.
// Run: node --test tests/contract/   (needs target/release/larch; ./check.sh builds it)
import { describe, test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { appendFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { BIN, build, git, write, javaFile } from '../scenarios/build.mjs';
import { startServer } from '../scenarios/server.mjs';

let root, dirs, cache;
const servers = [];
before(() => {
  root = mkdtempSync(join(tmpdir(), 'cg-live-'));
  cache = join(root, 'cache');
  dirs = build(join(root, 'repos'), ['worktree:chain', 'worktree:quiet']);
});
after(async () => {
  await Promise.all(servers.map(s => s.stop()));
  rmSync(root, { recursive: true, force: true });
});

const times = [];
after(() => {
  if (process.env.LARCH_TIMES) {
    appendFileSync(process.env.LARCH_TIMES, times.map(x => JSON.stringify({ bin: BIN, ...x }) + '\n').join(''));
  }
});

/** Runs action, then waits for the result; records and reports the time of both together as one update. */
async function timed(t, step, action, wait) {
  const start = performance.now();
  await action();
  const result = await wait();
  const ms = Math.round(performance.now() - start);
  times.push({ step, ms });
  t.diagnostic(`update: ${step}: ${ms} ms`);
  return result;
}

const kinds = t => t.positions.map(p => p.kind).join(',');
const fqns = (t, kind) => t.changes.filter(c => c.kind === kind).map(c => t.types[c.type].fqn).sort();

// One test at a time: a second server would load the machine and change the times.
describe('live mode', { concurrency: 1 }, () => {
  test('edit, keep a snapshot, commit, switch branch', async t => {
    const repo = dirs['worktree:chain'];
    // A long quiet period: snapshots are kept only by the POST, so each step is certain.
    const s = await startServer(repo, { cache, quietMs: 600_000 });
    servers.push(s);
    let x = await s.timeline();
    assert.equal(kinds(x), 'base,local,live');
    assert.deepEqual(fqns(x, 'ADDED'), ['org.example.core.Cache', 'org.example.core.Index']);

    x = await timed(t, 'edit a file', () => write(repo, ...javaFile('core', 'org.example.core.Journal',
      'public class $ { Writer writer; }')), () => s.until(async () => {
      const y = await s.timeline();
      return fqns(y, 'ADDED').includes('org.example.core.Journal') && y;
    }, 'the new file in the live step'));
    assert.equal(kinds(x), 'base,local,live');

    x = await timed(t, 'keep a snapshot', async () => {
      const r = await s.get('/api/snapshot', { method: 'POST' });
      assert.deepEqual(await r.json(), { added: true });
    }, () => s.until(async () => { const y = await s.timeline(); return kinds(y) === 'base,local,snapshot' && y; },
      'a kept snapshot'));
    assert.match(x.positions[2].subject, /^Snapshot 1/);

    x = await timed(t, 'commit', () => {
      git(repo, 'add', '.');
      git(repo, 'commit', '-q', '-m', 'Commit the work');
    }, () => s.until(async () => { const y = await s.timeline(); return kinds(y) === 'base,local,local' && y; },
      'the commit as a local step'));
    assert.equal(x.positions[2].subject, 'Commit the work');
    assert.deepEqual(x.prs.map(p => p.kind), ['local']);

    x = await timed(t, 'switch branch', () => git(repo, 'switch', '-q', 'dev'),
      () => s.until(async () => { const y = await s.timeline(); return y.sync.branch === 'dev' && y; },
        'the branch switch'));
    assert.equal(kinds(x), 'base');
    assert.ok(x.selections.whole, 'a branch equal to its base still has the whole selection');
    await s.stop();
  });

  test('the working tree becomes a kept snapshot after the quiet period', async () => {
    const s = await startServer(dirs['worktree:quiet'], { cache, quietMs: 300 });
    servers.push(s);
    const t = await s.until(async () => { const x = await s.timeline(); return kinds(x) === 'base,local,snapshot' && x; },
      'the snapshot kept by the quiet period');
    assert.equal(t.prs.at(-1).kind, 'worktree');
    await s.ticks(3);
    assert.equal(kinds(await s.timeline()), 'base,local,snapshot', 'no new step while nothing changes');
    await s.stop();
  });
});
