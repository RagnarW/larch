// The timeline format that `larch index` writes (docs/plan.md, "The timeline format"), and the computation of one
// view.

export interface Key { repo: string; baseOid: string; prs: number[]; headOids: string[] }
/**
 * A segment of the timeline: a GitHub PR, the commits that are not pushed (kind 'local', number 0), or the snapshots
 * of the working tree after HEAD (kind 'worktree', number -1).
 */
export interface PrInfo {
  number: number; kind: 'pr' | 'local' | 'worktree'; title: string; url: string; headRefName: string; headOid: string; segmentBase: string;
  linear: boolean; firstPos: number; lastPos: number; mergeCommits: number; description: string;
}
/**
 * 'proposal': a version of a plan, drawn on the last real position. A plan view has one for each
 * version, in order. Its sha is not a commit.
 */
export type PosKind = 'base' | 'commit' | 'local' | 'snapshot' | 'live' | 'proposal';
export interface Pos {
  pos: number; sha: string; subject: string; body: string; pr?: number; prBoundary: boolean; breakBefore: boolean;
  kind: PosKind; time?: string;
}
/** The local checkout compared with the top PR. */
export interface Sync {
  branch?: string; head: string; detached: boolean;
  state: 'same' | 'ahead' | 'behind' | 'diverged' | 'unrelated' | 'no-pr' | 'remote';
  pr?: number; prHead?: string; ahead: number; behind: number; onPr?: number; tail: boolean; note: string;
}
export const LOCAL = 0, WORKTREE = -1;
/** "#101", "Local" for the commits that are not pushed, "Working tree" for the snapshots. */
export const segName = (n: number) => n === LOCAL ? 'Local' : n === WORKTREE ? 'Working tree' : '#' + n;
/** A snapshot or the live working tree has no real commit to show, only a time. */
export const isSnapshot = (p: Pos) => p.kind === 'snapshot' || p.kind === 'live';
export interface TypeInfo { id: number; fqn: string; name: string; kind: string; module: number; test: boolean }
export type ChangeKind = 'ADDED' | 'REMOVED' | 'MOVED' | 'SIG' | 'BODY';
export interface ChangeEvent { pos: number; type: number; kind: ChangeKind; movedFrom?: number; members?: string[] }
export interface Interval { from: number; to?: number; kind: number }
export interface EdgeInfo { source: number; target: number; intervals: Interval[] }
export type RelatedState = 'NEWLY_USED' | 'NO_LONGER_USED' | 'USE_MOVED' | 'REFACTOR_MOVE';
export interface Related { type: number; score: number; state: RelatedState; startedBy: number[]; stoppedBy: number[] }
export interface Ranked { type: number; score: number }
/** A precomputed selection: one per PR ('pr:<n>'), one per commit ('c:<pos>') and one for the stack ('whole'). */
export interface Selection {
  id: string; label: string; from: number; to: number; touched: number[]; related: Related[]; context: Ranked[];
}
/** A flow file, as the indexer copies it into the flows section. */
export interface FlowAnchor { fqn: string; role: 'primary' | 'secondary' }
export interface FlowVariant { title?: string; description?: string; anchors: FlowAnchor[] }
export interface FlowStep {
  id: string; number: number; title: string; lane: string; kind: 'step' | 'decision'; when?: 'startup' | 'per-run';
  description: string; anchors: FlowAnchor[]; variants?: Record<string, FlowVariant>;
}
export interface FlowPath { id: string; label: string; default: boolean }
export interface FlowLane { id: string; name: string; kind: 'thread' | 'role' | 'layer' }
export type HandoffKind = 'direct' | 'timer' | 'commit' | 'network' | 'listener' | 'dispatch' | 'shared-state';
export interface Handoff { from: string; to: string; kind: HandoffKind; carries: string }
export interface FlowDef {
  id: string; title: string; checkedAt: string; paths: FlowPath[]; lanes: FlowLane[]; steps: FlowStep[]; handoffs: Handoff[];
}
/** The anchors of a step (with its variants) at one kept position: FQN to type id. Null or absent: does not resolve there. */
export interface StepAnchors { pos: number; anchors: Record<string, number | null> }
/** A commit on the files of the primary anchors. `new`: the commit added one of the files. */
export interface StepCommit { sha: string; date: string; subject: string; new: boolean }
/** `drift`: commits on the primary anchor files after `checkedAt`; null when `checkedAt` is not a commit of the repo. */
export interface StepInfo { id: string; anchors: StepAnchors[]; history: StepCommit[]; drift: number | null }
/** One flow: its definition, the data for each step in flow order, and selection id → touched step ids. */
export interface FlowEntry { flow: FlowDef; steps: StepInfo[]; touched: Record<string, string[]> }

export interface Data {
  key: Key; generatedAt: string; warnings: string[]; prs: PrInfo[]; positions: Pos[];
  modules: string[]; types: TypeInfo[]; changes: ChangeEvent[]; edges: EdgeInfo[];
  selections: Record<string, Selection>; sync?: Sync; flows: FlowEntry[]; proposal?: ProposalSection;
  proposals?: ProposalSummary[];
}

/**
 * One entry of the proposal list, in display order. bound: the proposal of the proposal section.
 * branchExists: its branch is a local branch or origin/branch.
 */
export interface ProposalSummary {
  name: string; title: string; branch?: string; counted: number; agreed?: number; date: string; bound: boolean;
  branchExists: boolean;
}

/** A plan item of a proposal version. */
export interface ProposalItem {
  id: string; op: 'add' | 'move' | 'remove' | 'edge' | 'unedge'; type?: string; to?: string; from?: string;
  kind?: string; why?: string;
}
/** items: mapped through the realized-as notes by the indexer. */
export interface ProposalVersion {
  number: number; date: string; note: string; items: ProposalItem[]; split?: { name: string; items: string[] }[];
}
/** A divergence note from notes.jsonl. fqn: the real FQN of a 'realized-as' note. */
export interface ProposalNote { date: string; item: string; kind: 'note' | 'realized-as'; text: string; fqn?: string }
/**
 * How a change that is not planned follows from the plan: it has an edge with a type that item `item` names. out: the
 * change uses that type (else that type uses it). past: the edge is only at the start.
 */
export interface ProposalLink { item: string; type: number; out: boolean; past: boolean }
/**
 * The compare groups of one selection: item ids, and type ids and edges done but not planned. links: for each type,
 * how it follows from the plan, or null; an edge's item: the item that names one of its ends. changed: types whose
 * signature or body changed and that no item names, with changedLinks the same way.
 */
export interface ProposalCompare {
  asPlanned: string[]; notDone: string[];
  notPlanned: {
    types: number[]; links?: (ProposalLink | null)[];
    edges: { source: number; target: number; kind: string; op: 'edge' | 'unedge'; item?: string }[];
    changed?: number[]; changedLinks?: (ProposalLink | null)[];
  };
}
/**
 * The proposal section. counted: the number of the version that counts (agreed, else latest).
 * compare: selection id ('whole', 'pr:<n>') → the three groups. bound: false for a proposal opened off its branch
 * (compare is then empty).
 */
export interface ProposalSection {
  name: string; title: string; branch?: string; bound: boolean; versions: ProposalVersion[]; agreed?: number; counted: number; notes: ProposalNote[];
  compare: Record<string, ProposalCompare>;
}

/**
 * The range to show. `key` names the precomputed selection whose related and context sets apply; `from` and `to`
 * give the range for the change events and edges (a change at p is the step from p-1 to p).
 */
export interface Spec { key: string; from: number; to: number; label: string; url?: string }

/** test: test classes, in the production view. prod, unit: production classes and unit tests, in the test view. testView: the test view, with tests on top and the classes that they use beneath (a spike). */
export interface Toggles { prod: boolean; test: boolean; unit: boolean; ctx: boolean; testView: boolean }

export type NodeRole = 'touched' | 'related' | 'context';

export interface ViewNode {
  t: TypeInfo;
  role: NodeRole;
  change?: ChangeKind;   // touched
  movedFrom?: TypeInfo;
  members?: string[];
  state?: RelatedState;  // related
  startedBy?: TypeInfo[];
  stoppedBy?: TypeInfo[];
  score?: number;
  testUse?: boolean;     // context: a class that a changed test uses (test view)
}

export type EdgeChange = 'added' | 'removed' | 'same';
/** A class-level edge between two type ids. A moved type keeps its edges (old id → new id). */
export interface ViewEdge { s: number; t: number; change: EdgeChange; bits: number; muted: boolean }

export interface View {
  spec: Spec;
  nodes: Map<number, ViewNode>;
  edges: ViewEdge[];
  hiddenRelated: number;   // related types not shown because of the cap
  testView: boolean;       // tests get their own package boxes, above the classes that they use
  unitTests: number;       // changed unit tests in this range (test view), shown or not; Unit tests off also hides
                           // the test helpers that only unit tests use
  untested: number;        // changed production classes that no shown test uses directly (test view, hidden)
}

/** An integration test: its name ends in IT, or its module is an integration test module. */
function integrationTest(data: Data, t: TypeInfo): boolean {
  const mod = data.modules[t.module].split('/').pop() ?? '';
  return /IT$/.test(t.name) || /(^|[-_.])it$|integration/i.test(mod);
}

/**
 * The unit tests among `ids`: a test named after a production class that it uses (XTest uses X), and not an
 * integration test. A count of the classes that a test uses does not work: a unit test uses 10 to 30.
 */
export function unitTests(data: Data, ids: Set<number>, from: number, to: number): Set<number> {
  const out = new Set<number>();
  for (const e of data.edges) {
    if (!ids.has(e.source) || out.has(e.source)) continue;
    const s = data.types[e.source], t = data.types[e.target];
    if (!s.test || t.test || !/Tests?$/.test(s.name) || integrationTest(data, s)) continue;
    if (t.name !== s.name.replace(/Tests?$/, '')) continue;
    if (edgeAt(e, from) !== undefined || edgeAt(e, to) !== undefined) out.add(e.source);
  }
  return out;
}

/**
 * The changed tests that Unit tests off hides, in the test view: the unit tests among `changed`, and the other test
 * classes among them that only hidden tests use: helpers, fixtures, base classes, and a helper of a helper. The users
 * of a class are the test classes that use it at either end of the range, changed or not.
 * `old` maps the id of a moved test to its id before the move, so that its uses before the move count.
 */
export function hiddenTests(data: Data, changed: Set<number>, old: Map<number, number>, from: number,
                            to: number): { units: Set<number>; hidden: Set<number> } {
  const users = new Map<number, Set<number>>();
  for (const e of data.edges) {
    if (e.source === e.target || !data.types[e.source].test || !data.types[e.target].test) continue;
    if (edgeAt(e, from) === undefined && edgeAt(e, to) === undefined) continue;
    if (!users.has(e.target)) users.set(e.target, new Set());
    users.get(e.target)!.add(e.source);
  }
  const all = new Set([...changed, ...old.values()]);
  for (const id of changed) for (const u of users.get(id) ?? []) all.add(u);
  const found = unitTests(data, all, from, to);
  const units = new Set([...changed].filter(id => found.has(id) || found.has(old.get(id) ?? -1)));
  const hidden = new Set([...found, ...units]);
  const helpers = [...changed].filter(id => data.types[id].test && !units.has(id));
  for (let more = true; more;) {
    more = false;
    for (const id of helpers) {
      const us = users.get(id);
      if (hidden.has(id) || !us?.size || ![...us].every(u => hidden.has(u))) continue;
      hidden.add(id);
      more = true;
    }
  }
  return { units, hidden: new Set([...hidden].filter(id => changed.has(id))) };
}

export const RELATED_STEP = 12;

export const EXTENDS = 1, IMPLEMENTS = 2, FIELD = 4, SIGNATURE = 8, BODY = 16, CREATES = 32;
const KIND_NAMES: [number, string][] = [[EXTENDS, 'extends'], [IMPLEMENTS, 'implements'], [FIELD, 'field'],
  [SIGNATURE, 'signature'], [BODY, 'body'], [CREATES, 'creates']];
export const kindNames = (bits: number) => KIND_NAMES.filter(([b]) => bits & b).map(([, n]) => n);

export function pkgOf(fqn: string): string {
  const i = fqn.lastIndexOf('.');
  return i < 0 ? '' : fqn.slice(0, i);
}

/** The PR whose commits hold position `pos`. Position 0 (the base) belongs to the first PR. */
export function prAt(data: Data, pos: number): PrInfo {
  const n = data.positions[pos]?.pr;
  return data.prs.find(p => p.number === n)
    ?? data.prs.find(p => pos >= p.firstPos && pos <= p.lastPos)
    ?? data.prs.find(p => pos < p.firstPos) ?? data.prs[data.prs.length - 1];
}

/**
 * Net change per type between two positions, from the change events in order. A type that is added and removed
 * again is left out. A type that is added and then moved counts as added at its new name.
 */
function netChanges(data: Data, from: number, to: number): Map<number, ChangeEvent> {
  const net = new Map<number, ChangeEvent>();
  const merge = (a?: string[], b?: string[]) => {
    const all = [...new Set([...(a ?? []), ...(b ?? [])])];
    return all.length ? all : undefined;
  };
  for (const c of data.changes) {
    if (c.pos <= from || c.pos > to) continue;
    const prev = net.get(c.type);
    switch (c.kind) {
      case 'ADDED':
        net.set(c.type, { ...c });
        break;
      case 'REMOVED':
        if (prev?.kind === 'ADDED') net.delete(c.type);
        else net.set(c.type, { ...c, movedFrom: prev?.movedFrom, members: undefined });
        break;
      case 'MOVED': {
        const old = c.movedFrom !== undefined ? net.get(c.movedFrom) : undefined;
        if (c.movedFrom !== undefined) net.delete(c.movedFrom);
        if (old?.kind === 'ADDED') net.set(c.type, { ...c, kind: 'ADDED', movedFrom: undefined, members: undefined });
        else net.set(c.type, { ...c, movedFrom: old?.movedFrom ?? c.movedFrom, members: merge(old?.members, c.members) });
        break;
      }
      default: {
        if (prev && (prev.kind === 'ADDED' || prev.kind === 'MOVED')) {
          net.set(c.type, { ...prev, pos: c.pos, members: merge(prev.members, c.members) });
        } else {
          const kind = prev?.kind === 'SIG' || c.kind === 'SIG' ? 'SIG' : 'BODY';
          net.set(c.type, { ...c, kind, members: merge(prev?.members, c.members) });
        }
      }
    }
  }
  return net;
}

/** The kind bits of the edge at position `pos`, or undefined when it does not exist there. */
export function edgeAt(e: EdgeInfo, pos: number): number | undefined {
  for (const i of e.intervals) {
    if (i.from <= pos && (i.to === undefined || i.to > pos)) return i.kind;
  }
  return undefined;
}

/**
 * The view of a range: touched types, related types (only those that a type touched in the range starts or stops
 * using, so "PR up to commit k" works), context types, and the class edges with a touched type at one end or that
 * the range adds or removes. With `prune`, only the context types with a drawn edge stay (pruneContext).
 */
export function computeView(data: Data, spec: Spec, toggles: Toggles, relatedLimit: number, prune = true): View {
  const types = data.types;
  const selection = data.selections[spec.key];
  const { from, to } = spec;
  const net = netChanges(data, from, to);
  // A moved type keeps its edges: old id → new id.
  const alias = new Map<number, number>();
  for (const c of net.values()) if (c.movedFrom !== undefined) alias.set(c.movedFrom, c.type);
  const old = new Map([...alias].map(([o, n]) => [n, o]));
  const { units, hidden } = toggles.testView ? hiddenTests(data, new Set(net.keys()), old, from, to)
    : { units: new Set<number>(), hidden: new Set<number>() };
  const hideUnits = toggles.testView && !toggles.unit;
  // Each view has its own checkboxes: test classes in the production view, production classes in the test view.
  const visible = (t: TypeInfo) => toggles.testView ? (t.test ? !(hideUnits && hidden.has(t.id)) : toggles.prod)
    : !t.test || toggles.test;

  const nodes = new Map<number, ViewNode>();
  for (const c of net.values()) {
    const t = types[c.type];
    if (!visible(t)) continue;
    nodes.set(t.id, { t, role: 'touched', change: c.kind, members: c.members,
      movedFrom: c.movedFrom !== undefined ? types[c.movedFrom] : undefined });
  }
  const touchedIds = new Set(net.keys());
  const candidates = selection.related.filter(r =>
    [...r.startedBy, ...r.stoppedBy].some(id => touchedIds.has(id)) && visible(types[r.type]) && !nodes.has(r.type));
  // A use that only moved by refactoring is noise: it is not shown, and an edge to it is muted when the class is on
  // the map for another reason (as context, or because a test uses it).
  const real = candidates.filter(r => r.state !== 'REFACTOR_MOVE');
  for (const r of real.slice(0, relatedLimit)) {
    nodes.set(r.type, { t: types[r.type], role: 'related', state: r.state, score: r.score,
      startedBy: r.startedBy.map(i => types[i]), stoppedBy: r.stoppedBy.map(i => types[i]) });
  }
  const refactorTargets = new Set(selection.related.filter(r => r.state === 'REFACTOR_MOVE').map(r => r.type));
  for (const c of selection.context) {
    const t = types[c.type];
    if (!nodes.has(t.id) && visible(t)) nodes.set(t.id, { t, role: 'context', score: c.score });
  }
  // The production classes that a shown test uses at either end of the range. Only those in a package that keeps a
  // class of the change stay (after the filter below): all of them would flood the map with utility packages.
  const pkgKey = (t: TypeInfo) => t.module + '|' + pkgOf(t.fqn);
  const byTests = new Set<number>();
  if (toggles.testView) {
    const tests = new Set([...nodes.values()].filter(n => n.role === 'touched' && n.t.test).map(n => n.t.id));
    for (const e of data.edges) {
      if (!tests.has(alias.get(e.source) ?? e.source)) continue;
      if (edgeAt(e, from) === undefined && edgeAt(e, to) === undefined) continue;
      const t = types[alias.get(e.target) ?? e.target], n = nodes.get(t.id);
      if (t.test) continue;
      if (!n) { nodes.set(t.id, { t, role: 'context', score: 0, testUse: true }); byTests.add(t.id); }
      else if (n.role === 'context') n.testUse = true;
    }
  }

  // Edges: compare existence at `from` and `to`. A moved type keeps its edges (old id → new id).
  const before = new Map<string, number>();
  const after = new Map<string, number>();
  for (const e of data.edges) {
    const k0 = edgeAt(e, from), k1 = edgeAt(e, to);
    if (k0 !== undefined) before.set((alias.get(e.source) ?? e.source) + '>' + (alias.get(e.target) ?? e.target), k0);
    if (k1 !== undefined) after.set(e.source + '>' + e.target, k1);
  }
  const edges: ViewEdge[] = [];
  for (const key of new Set([...before.keys(), ...after.keys()])) {
    const [s, t] = key.split('>').map(Number);
    const ns = nodes.get(s), nt = nodes.get(t);
    if (!ns || !nt || s === t) continue;
    const b = before.get(key), a = after.get(key);
    const change: EdgeChange = b === undefined ? 'added' : a === undefined ? 'removed' : 'same';
    // An edge that the range adds or removes is a change of its own: a plan item `edge` changes no class.
    if (ns.role !== 'touched' && nt.role !== 'touched' && change === 'same') continue;
    const muted = change !== 'same' && (refactorTargets.has(s) || refactorTargets.has(t));
    edges.push({ s, t, change, bits: a ?? b ?? 0, muted });
  }
  // The test view keeps only the production classes that a shown test uses directly. The tests reach most other
  // classes of the change only through a test harness, 3 to 5 steps away, where almost everything is reachable.
  let untested = 0, shownEdges = edges;
  if (toggles.testView) {
    const used = new Set<number>();
    for (const e of edges) {
      const ts = nodes.get(e.s)!.t.test, tt = nodes.get(e.t)!.t.test;
      if (ts && !tt) used.add(e.t);
      if (tt && !ts) used.add(e.s);
    }
    for (const [id, n] of [...nodes]) {
      if (n.t.test || used.has(id)) continue;
      if (n.role === 'touched') untested++;
      nodes.delete(id);
    }
    // A class that came in only because a test uses it needs a package that still holds a class of the change.
    const kept = new Set([...nodes.values()].filter(n => n.role !== 'context' && !n.t.test).map(n => pkgKey(n.t)));
    for (const id of byTests) if (!kept.has(pkgKey(types[id]))) nodes.delete(id);
    shownEdges = edges.filter(e => nodes.has(e.s) && nodes.has(e.t));
  }
  const view: View = { spec, nodes, edges: shownEdges,
    hiddenRelated: toggles.testView ? 0 : Math.max(0, real.length - relatedLimit),
    testView: toggles.testView, unitTests: units.size, untested };
  return prune ? pruneContext(view) : view;
}

/**
 * The view without its context types that have no drawn edge: a context type is there to show what the change
 * connects to, and one with no edge tells nothing. The types in `keep` stay (the split view keeps the types of the
 * other pane, so that both panes have one layout).
 */
export function pruneContext(v: View, keep: ReadonlySet<number> = new Set()): View {
  const linked = new Set(v.edges.flatMap(e => [e.s, e.t]));
  const nodes = new Map([...v.nodes].filter(([id, n]) => n.role !== 'context' || linked.has(id) || keep.has(id)));
  return { ...v, nodes };
}

/** PR numbers whose commits change the type, in stack order. */
export function prsTouching(data: Data, typeId: number): number[] {
  const set = new Set<number>();
  for (const c of data.changes) {
    if (c.type !== typeId && c.movedFrom !== typeId) continue;
    const p = data.positions[c.pos]?.pr;
    if (p !== undefined && p !== null) set.add(p);
  }
  return data.prs.map(p => p.number).filter(n => set.has(n));
}

/** Types that `typeId` creates (`new X(...)`) and types that create it, at position `pos`. */
export function creations(data: Data, typeId: number, pos: number): { creates: TypeInfo[]; createdBy: TypeInfo[] } {
  const creates: TypeInfo[] = [], createdBy: TypeInfo[] = [];
  for (const e of data.edges) {
    if (e.source !== typeId && e.target !== typeId) continue;
    const bits = edgeAt(e, pos);
    if (bits === undefined || !(bits & CREATES)) continue;
    if (e.source === typeId) creates.push(data.types[e.target]);
    else createdBy.push(data.types[e.source]);
  }
  const byName = (a: TypeInfo, b: TypeInfo) => a.name.localeCompare(b.name);
  return { creates: creates.sort(byName), createdBy: createdBy.sort(byName) };
}
