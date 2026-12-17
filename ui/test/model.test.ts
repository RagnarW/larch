// Unit tests for the view of a range: the production view and the test view, with their checkboxes.
// Run: node --test test/ (Node 22.18 or later runs TypeScript without a build step).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { computeView, unitTests } from '../src/model.ts';
import type { ChangeEvent, Data, EdgeInfo, Related, Toggles, TypeInfo } from '../src/model.ts';
import { union } from '../src/split.ts';

// A small timeline with one commit (position 1). Types are given as 'module:pkg.Name', with a trailing '*' for a test
// class. Edges are 'Source>Target', present at both ends of the range unless given with intervals.
interface Spec {
  types: string[];
  changed: string[];
  edges?: (string | [string, { from: number; to?: number }])[];
  related?: [string, Related['state']][];
  context?: string[];
}
const MODULES = ['core', 'app', 'core-it', 'integration-tests'];

function timeline(s: Spec): Data {
  const types: TypeInfo[] = s.types.map((spec, id) => {
    const test = spec.endsWith('*');
    const [mod, fqn] = spec.replace(/\*$/, '').split(':');
    return { id, fqn, name: fqn.slice(fqn.lastIndexOf('.') + 1), kind: 'class', module: MODULES.indexOf(mod), test };
  });
  const id = (name: string) => {
    const t = types.find(x => x.name === name);
    if (!t) throw new Error('no type ' + name);
    return t.id;
  };
  const changes: ChangeEvent[] = s.changed.map(n => ({ pos: 1, type: id(n), kind: 'BODY' }));
  const edges: EdgeInfo[] = (s.edges ?? []).map(e => {
    const [key, at] = typeof e === 'string' ? [e, { from: 0 }] : e;
    const [a, b] = key.split('>');
    return { source: id(a), target: id(b), intervals: [{ ...at, kind: 16 }] };
  });
  const related: Related[] = (s.related ?? []).map(([n, state]) =>
    ({ type: id(n), score: 1, state, startedBy: [changes[0].type], stoppedBy: [] }));
  const context = (s.context ?? []).map(n => ({ type: id(n), score: 1 }));
  return {
    key: { repo: 'r', baseOid: '0', prs: [1], headOids: ['1'] }, generatedAt: '', warnings: [], prs: [], positions: [],
    modules: MODULES, types, changes, edges, flows: [],
    selections: { 'pr:1': { id: 'pr:1', label: '#1', from: 0, to: 1, touched: changes.map(c => c.type), related, context } },
  };
}

const SPEC = { key: 'pr:1', from: 0, to: 1, label: '#1' };
const PRODUCTION: Toggles = { prod: true, test: false, unit: true, ctx: false, moves: false, testView: false };
const TESTS: Toggles = { ...PRODUCTION, testView: true };

function view(d: Data, toggles: Toggles, relatedLimit = 12) {
  const v = computeView(d, SPEC, toggles, relatedLimit);
  const names = [...v.nodes.values()].map(n => n.t.name).sort();
  return { v, names };
}
const ids = (d: Data, names: string[]) => new Set(names.map(n => d.types.find(t => t.name === n)!.id));
const unitNames = (d: Data, names: string[], from = 0, to = 1) =>
  [...unitTests(d, ids(d, names), from, to)].map(i => d.types[i].name).sort();

// ---------------------------------------------------------------- the unit test rule

test('a test named after a production class that it uses is a unit test', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.Store', 'core:a.CacheTest*', 'core:a.StoreTests*'],
    changed: ['CacheTest', 'StoreTests'], edges: ['CacheTest>Cache', 'StoreTests>Store'],
  });
  assert.deepEqual(unitNames(d, ['CacheTest', 'StoreTests']), ['CacheTest', 'StoreTests']);
});

test('a test that does not use the class of its name is not a unit test', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.Store', 'core:a.CacheTest*', 'core:a.CatchUpTest*'],
    changed: ['CacheTest', 'CatchUpTest'], edges: ['CacheTest>Store', 'CatchUpTest>Cache'],
  });
  assert.deepEqual(unitNames(d, ['CacheTest', 'CatchUpTest']), []);
});

test('an integration test is not a unit test: a name that ends in IT, an -it module, an integration module', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.CacheIT*', 'core-it:a.CacheTest*', 'integration-tests:b.CacheTest*'],
    changed: ['CacheIT'], edges: ['CacheIT>Cache'],
  });
  // Two classes share the name CacheTest: give them edges by id.
  d.edges.push({ source: 2, target: 0, intervals: [{ from: 0, kind: 16 }] });
  d.edges.push({ source: 3, target: 0, intervals: [{ from: 0, kind: 16 }] });
  assert.deepEqual([...unitTests(d, new Set([1, 2, 3]), 0, 1)], []);
});

test('a test named after a test class is not a unit test', () => {
  const d = timeline({ types: ['core:a.Fixture*', 'core:a.FixtureTest*'], changed: ['FixtureTest'], edges: ['FixtureTest>Fixture'] });
  assert.deepEqual(unitNames(d, ['FixtureTest']), []);
});

test('the use counts at either end of the range, and not outside it', () => {
  const d = timeline({
    types: ['core:a.Old', 'core:a.New', 'core:a.Later', 'core:a.OldTest*', 'core:a.NewTest*', 'core:a.LaterTest*'],
    changed: ['OldTest', 'NewTest'],
    edges: [['OldTest>Old', { from: 0, to: 1 }], ['NewTest>New', { from: 1 }], ['LaterTest>Later', { from: 2 }]],
  });
  assert.deepEqual(unitNames(d, ['OldTest', 'NewTest', 'LaterTest']), ['NewTest', 'OldTest']);
});

test('only the given classes are checked', () => {
  const d = timeline({ types: ['core:a.Cache', 'core:a.CacheTest*'], changed: ['CacheTest'], edges: ['CacheTest>Cache'] });
  assert.deepEqual(unitNames(d, ['Cache']), []);
});

// ---------------------------------------------------------------- the production view

// A change with a unit test, an integration test, and production classes that no test uses.
const MIXED: Spec = {
  types: ['core:a.Cache', 'core:a.Store', 'core:a.Codec', 'core:a.Clock', 'app:b.Api', 'core:a.CacheTest*',
    'core-it:c.WriteIT*', 'core:a.Pricing', 'core:a.Rates'],
  changed: ['Cache', 'Store', 'Api', 'CacheTest', 'WriteIT'],
  edges: ['CacheTest>Cache', 'CacheTest>Clock', 'WriteIT>Store', 'WriteIT>Codec', 'Api>Cache', 'Api>Pricing'],
  related: [['Pricing', 'NEWLY_USED'], ['Rates', 'NEWLY_USED']],
};

test('the production view shows production classes, and tests only with the Test classes checkbox', () => {
  const d = timeline(MIXED);
  const { v, names } = view(d, PRODUCTION);
  assert.deepEqual(names, ['Api', 'Cache', 'Pricing', 'Rates', 'Store']);
  assert.equal(v.testView, false);
  assert.equal(v.untested, 0);
  assert.equal(v.unitTests, 0);
  assert.deepEqual(view(d, { ...PRODUCTION, test: true }).names, ['Api', 'Cache', 'CacheTest', 'Pricing', 'Rates', 'Store', 'WriteIT']);
});

test('the production view ignores the checkboxes of the test view', () => {
  const d = timeline(MIXED);
  assert.deepEqual(view(d, { ...PRODUCTION, prod: false, unit: false }).names, view(d, PRODUCTION).names);
  assert.deepEqual(view(d, { ...PRODUCTION, test: true, unit: false }).names, view(d, { ...PRODUCTION, test: true }).names);
});

test('the production view caps the related classes', () => {
  const d = timeline(MIXED);
  const { v, names } = view(d, PRODUCTION, 1);
  assert.equal(v.hiddenRelated, 1);
  assert.ok(names.includes('Pricing') !== names.includes('Rates'));
});

// ---------------------------------------------------------------- the test view

test('the test view keeps only the production classes that a shown test uses directly', () => {
  const d = timeline(MIXED);
  const { v, names } = view(d, TESTS);
  // Api is changed, Pricing and Rates are related: no test uses them. Clock and Codec are not in the change, and
  // their package holds a changed class, so they come in as context.
  assert.deepEqual(names, ['Cache', 'CacheTest', 'Clock', 'Codec', 'Store', 'WriteIT']);
  assert.equal(v.testView, true);
  assert.equal(v.untested, 1);
  assert.equal(v.unitTests, 1);
  assert.equal(v.hiddenRelated, 0);
  for (const n of ['Clock', 'Codec']) {
    const node = [...v.nodes.values()].find(x => x.t.name === n)!;
    assert.equal(node.role, 'context');
    assert.equal(node.testUse, true);
  }
});

test('the test view has no cap on related classes: it shows only those that a test uses', () => {
  const d = timeline(MIXED);
  const { v } = view(d, TESTS, 1);
  assert.equal(v.hiddenRelated, 0);
});

test('the test view draws no edge to a hidden class', () => {
  const d = timeline(MIXED);
  const { v } = view(d, TESTS);
  for (const e of v.edges) assert.ok(v.nodes.has(e.s) && v.nodes.has(e.t), `edge ${e.s}>${e.t}`);
  const api = d.types.find(t => t.name === 'Api')!.id;
  assert.ok(!v.edges.some(e => e.s === api || e.t === api));
});

test('the test view with Test classes off still shows the tests', () => {
  const d = timeline(MIXED);
  assert.deepEqual(view(d, { ...TESTS, test: false }).names, view(d, { ...TESTS, test: true }).names);
});

test('Unit tests off hides the unit tests and the classes that only they use', () => {
  const d = timeline(MIXED);
  const { v, names } = view(d, { ...TESTS, unit: false });
  assert.deepEqual(names, ['Codec', 'Store', 'WriteIT']);
  assert.equal(v.unitTests, 1);
  assert.equal(v.untested, 2);
});

test('Production classes off gives a plain view of the tests', () => {
  const d = timeline(MIXED);
  const { v, names } = view(d, { ...TESTS, prod: false });
  assert.deepEqual(names, ['CacheTest', 'WriteIT']);
  assert.deepEqual(v.edges, []);
  assert.deepEqual(view(d, { ...TESTS, prod: false, unit: false }).names, ['WriteIT']);
});

test('a class that a test uses comes in as context only in a package that the change touches or uses', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.Clock', 'app:util.Strings', 'core:a.CacheTest*'],
    changed: ['Cache', 'CacheTest'],
    edges: ['CacheTest>Cache', 'CacheTest>Clock', 'CacheTest>Strings'],
  });
  assert.deepEqual(view(d, TESTS).names, ['Cache', 'CacheTest', 'Clock']);
});

test('a class that a test stopped using in the range still counts as used', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.Store', 'core:a.StoreTest*'],
    changed: ['Cache', 'StoreTest'],
    edges: [['StoreTest>Cache', { from: 0, to: 1 }]],
  });
  const { v, names } = view(d, TESTS);
  assert.deepEqual(names, ['Cache', 'StoreTest']);
  assert.equal(v.edges[0].change, 'removed');
  assert.equal(v.untested, 0);
});

test('a related or context class that a test uses stays, with its role', () => {
  const d = timeline({
    types: ['core:a.Cache', 'core:a.Policy', 'core:a.Clock', 'core:a.CacheTest*'],
    changed: ['Cache', 'CacheTest'],
    edges: ['Cache>Policy', 'CacheTest>Policy', 'CacheTest>Clock'],
    related: [['Policy', 'NEWLY_USED']], context: ['Clock'],
  });
  const { v, names } = view(d, TESTS);
  assert.deepEqual(names, ['CacheTest', 'Clock', 'Policy']);
  const role = (n: string) => [...v.nodes.values()].find(x => x.t.name === n)!.role;
  assert.equal(role('Policy'), 'related');
  assert.equal(role('Clock'), 'context');
  assert.equal(v.untested, 1);
});

test('a change without test changes leaves the test view empty, with all changed classes counted', () => {
  const d = timeline({ types: ['core:a.Cache', 'core:a.Store'], changed: ['Cache', 'Store'], edges: ['Cache>Store'] });
  const { v, names } = view(d, TESTS);
  assert.deepEqual(names, []);
  assert.equal(v.untested, 2);
  assert.equal(v.unitTests, 0);
});

test('the compare view keeps the fields of the test view', () => {
  const d = timeline(MIXED);
  const a = computeView(d, SPEC, TESTS, 12);
  const u = union(a, computeView(d, SPEC, { ...TESTS, unit: false }, 12));
  assert.equal(u.testView, true);
  assert.equal(u.unitTests, a.unitTests);
  assert.equal(u.untested, a.untested);
});
