// Unit tests for the view of a first build that runs: its steps, the count of the step now, and the time.
// Run: node --test test/ (Node 22.18 or later runs TypeScript without a build step).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { buildView, clock } from '../src/progress.ts';

test('the steps before the last are done, the last runs, with its count when it has one', () => {
  const view = buildView({ steps: ['Finding the stack of pull request #12 on GitHub', 'Parsing 3,100 Java files'], done: 1240, total: 3100, seconds: 42 });
  assert.deepEqual(view.steps, [
    { text: 'Finding the stack of pull request #12 on GitHub', state: 'done' },
    { text: 'Parsing 3,100 Java files', state: 'active', count: '1,240 of 3,100' },
  ]);
  assert.equal(view.fraction, 0.4);
  assert.equal(view.time, '0:42');
});

test('a step with no count has no bar: the bar is indeterminate', () => {
  const view = buildView({ steps: ['Reading 3,100 Java files'], done: 0, total: 0, seconds: 75 });
  assert.equal(view.steps[0].count, undefined);
  assert.equal(view.fraction, undefined);
  assert.equal(view.time, '1:15');
});

test('before the first step, one step says that the build starts', () => {
  assert.deepEqual(buildView({ steps: [], done: 0, total: 0, seconds: 0 }).steps, [{ text: 'Starting', state: 'active' }]);
});

test('a count above the total does not make the bar overflow', () => {
  assert.equal(buildView({ steps: ['Parsing'], done: 12, total: 10, seconds: 1 }).fraction, 1);
});

test('the clock counts minutes, and hours when it must', () => {
  assert.deepEqual([0, 9, 61, 3600, 3725].map(clock), ['0:00', '0:09', '1:01', '1:00:00', '1:02:05']);
});
