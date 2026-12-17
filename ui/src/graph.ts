// The architecture graph of a view: modules contain packages, packages contain classes. The level of detail decides
// which modules and packages are open; class edges are bundled into edges between the visible boxes.
import { pkgOf } from './model';
import type { ChangeKind, Data, NodeRole, RelatedState, TypeInfo, View } from './model';

export type Level = 'modules' | 'packages' | 'classes';
export type Lod = 'auto' | Level;
export type ClassRole = NodeRole | 'ghost';
/** The key that decides order and counts: a change kind, a related state, 'ghost' or 'context'. */
export type ClassKey = ChangeKind | RelatedState | 'ghost' | 'context';

export interface ClassNode {
  id: string;            // 'C:<type id>', or 'G:<old type id>' for the old place of a moved type
  t: TypeInfo;
  pkg: PkgNode;
  role: ClassRole;
  key: ClassKey;
  change?: ChangeKind;
  state?: RelatedState;
  members?: string[];
  movedFrom?: TypeInfo;
  movedTo?: TypeInfo;
  startedBy?: TypeInfo[];
  stoppedBy?: TypeInfo[];
  testUse?: boolean;
}
export interface PkgNode {
  id: string;            // 'P:<module>|<package>', in the test view 'P:<module>|<package>|T' for its tests
  name: string; short: string; prefix: string; module: number;
  test: boolean;         // the test classes of a package, in their own box (test view)
  classes: ClassNode[];
  role: NodeRole;        // touched: holds a changed class; related: only newly / no longer used; else context
  counts: Partial<Record<ClassKey, number>>;
  visible: boolean;
  internal: ClassEdge[]; // class edges inside the package
}
export interface ModNode {
  id: string;            // 'M:<module>'
  mi: number; short: string; prefix: string;
  pkgs: PkgNode[];
  role: NodeRole;
  counts: Partial<Record<ClassKey, number>>;
}
export type ClassEdgeChange = 'added' | 'removed' | 'same' | 'moved';
export interface ClassEdge { s: string; t: string; change: ClassEdgeChange; bits: number; muted: boolean }
export type EdgeStyle = 'added' | 'removed' | 'mixed' | 'same' | 'moved' | 'quiet';
/** An edge between two visible boxes (module, package or class), bundling the class edges behind it. */
export interface AggEdge {
  id: string; source: string; target: string; items: ClassEdge[];
  added: number; removed: number; same: number; moved: number; quiet: number; total: number;
  style: EdgeStyle;
  labelParts: [string, 'added' | 'removed' | 'same' | 'moved'][];  // empty: no count label
}
export interface Graph {
  view: View;
  classes: Map<string, ClassNode>;
  pkgs: Map<string, PkgNode>;
  mods: Map<string, ModNode>;
  visPkgs: PkgNode[];
  classEdges: ClassEdge[];
  edges: AggEdge[];
  autoLevel: Level;
  level: Level;
  open: Set<string>;       // open packages
  modClosed: Set<string>;  // collapsed modules
}
export interface Overrides { pkg: Map<string, boolean>; mod: Map<string, boolean> }

export const ORDER: ClassKey[] = ['ADDED', 'MOVED', 'SIG', 'BODY', 'REMOVED', 'ghost', 'NEWLY_USED', 'USE_MOVED',
  'NO_LONGER_USED', 'REFACTOR_MOVE', 'context'];
const CHANGED: ClassKey[] = ['ADDED', 'MOVED', 'SIG', 'BODY', 'REMOVED'];
const USED: ClassKey[] = ['NEWLY_USED', 'NO_LONGER_USED', 'USE_MOVED', 'REFACTOR_MOVE'];
export const countOf = (counts: Partial<Record<ClassKey, number>>, keys: ClassKey[]) =>
  keys.reduce((s, k) => s + (counts[k] ?? 0), 0);
export const changedCount = (c: Partial<Record<ClassKey, number>>) => countOf(c, CHANGED);
export const usedCount = (c: Partial<Record<ClassKey, number>>) => countOf(c, USED);

/**
 * The prefix of a package is its first two names, the reverse domain name of its owner; the short name is the rest:
 * org.example.shop.order → prefix org.example, short shop.order. A package with two names or fewer keeps its last name
 * as the short name.
 */
export function splitPkg(name: string): { prefix: string; short: string } {
  const parts = name.split('.');
  const cut = parts.length > 2 ? 2 : parts.length - 1;
  return { prefix: parts.slice(0, cut).join('.'), short: parts.slice(cut).join('.') };
}
export function moduleName(data: Data, i: number): { short: string; prefix: string } {
  const p = data.modules[i].split('/');
  return { short: p[p.length - 1], prefix: p.slice(0, -1).join('/') };
}

/**
 * The level of detail that fits the size of the change, measured in changed classes and the packages that hold
 * them. Many: modules only. A few: open the packages that hold them. In between: packages.
 */
export function chooseLevel(changed: number, changedPkgs: number, visPkgs: number): Level {
  if (changedPkgs > 16 || changed > 100 || visPkgs > 32) return 'modules';
  if (changed <= 10 && changedPkgs <= 4) return 'classes';
  return 'packages';
}

/** The open packages and the collapsed modules of another graph, so that two graphs share one layout (split.ts). */
export interface Shape { open: Set<string>; modClosed: Set<string> }

/** Builds the graph of a view. With {@code shape}, the open and closed boxes come from it, not from the level. */
export function buildGraph(data: Data, view: View, lod: Lod, ov: Overrides, showContextPkgs: boolean,
                           showMoves: boolean, shape?: Shape): Graph {
  const pkgs = new Map<string, PkgNode>();
  const classes = new Map<string, ClassNode>();
  const pkgFor = (t: TypeInfo) => {
    const test = view.testView && t.test;
    const name = pkgOf(t.fqn), id = 'P:' + t.module + '|' + name + (test ? '|T' : '');
    let p = pkgs.get(id);
    if (!p) {
      const sp = splitPkg(name);
      p = { id, name, module: t.module, test, classes: [], role: 'context', counts: {}, visible: true, internal: [], ...sp,
        short: test ? sp.short + ' · tests' : sp.short };
      pkgs.set(id, p);
    }
    return p;
  };
  const addClass = (id: string, t: TypeInfo, role: ClassRole, key: ClassKey, extra: Partial<ClassNode>) => {
    const pkg = pkgFor(t);
    const c: ClassNode = { id, t, pkg, role, key, ...extra };
    pkg.classes.push(c);
    classes.set(id, c);
    return c;
  };
  for (const n of view.nodes.values()) {
    const key: ClassKey = n.role === 'touched' ? n.change! : n.role === 'related' ? n.state! : 'context';
    addClass('C:' + n.t.id, n.t, n.role, key, { change: n.change, state: n.state, members: n.members,
      movedFrom: n.movedFrom, startedBy: n.startedBy, stoppedBy: n.stoppedBy, testUse: n.testUse });
  }
  // A type moved to another package leaves a ghost in its old package, linked to its new place.
  const moveLinks: ClassEdge[] = [];
  for (const c of [...classes.values()]) {
    if (c.role !== 'touched' || !c.movedFrom) continue;
    if (pkgOf(c.movedFrom.fqn) === c.pkg.name && c.movedFrom.module === c.t.module) continue;
    // The old type can also be listed as related (no longer used). The ghost replaces it.
    const dup = classes.get('C:' + c.movedFrom.id);
    if (dup && dup.role !== 'touched') {
      classes.delete(dup.id);
      dup.pkg.classes.splice(dup.pkg.classes.indexOf(dup), 1);
    }
    const g = addClass('G:' + c.movedFrom.id, c.movedFrom, 'ghost', 'ghost', { movedTo: c.t });
    moveLinks.push({ s: g.id, t: c.id, change: 'moved', bits: 0, muted: false });
  }
  for (const p of pkgs.values()) {
    p.classes.sort((a, b) => ORDER.indexOf(a.key) - ORDER.indexOf(b.key) || a.t.name.localeCompare(b.t.name));
    const has = (r: ClassRole) => p.classes.some(c => c.role === r);
    p.role = has('touched') || has('ghost') ? 'touched' : has('related') ? 'related' : 'context';
    for (const c of p.classes) p.counts[c.key] = (p.counts[c.key] ?? 0) + 1;
    p.visible = p.classes.length > 0 && (p.role !== 'context' || showContextPkgs || p.classes.some(c => c.testUse));
  }
  const visPkgs = [...pkgs.values()].filter(p => p.visible);

  const mods = new Map<string, ModNode>();
  for (const p of visPkgs) {
    const id = 'M:' + p.module;
    let m = mods.get(id);
    if (!m) { m = { id, mi: p.module, pkgs: [], role: 'context', counts: {}, ...moduleName(data, p.module) }; mods.set(id, m); }
    m.pkgs.push(p);
    for (const [k, n] of Object.entries(p.counts) as [ClassKey, number][]) m.counts[k] = (m.counts[k] ?? 0) + n;
  }
  for (const m of mods.values()) {
    m.role = m.pkgs.some(p => p.role === 'touched') ? 'touched' : m.pkgs.some(p => p.role === 'related') ? 'related' : 'context';
  }

  // Level of detail: the level gives the default for each module and package; the user's clicks override it.
  const changed = [...classes.values()].filter(c => c.role === 'touched' && c.pkg.visible);
  const autoLevel = chooseLevel(changed.length, new Set(changed.map(c => c.pkg.id)).size, visPkgs.length);
  const level = lod === 'auto' ? autoLevel : lod;
  const modClosed = shape?.modClosed ?? new Set([...mods.keys()].filter(id => !(ov.mod.get(id) ?? level !== 'modules')));
  const open = shape?.open ?? new Set(visPkgs.filter(p => !modClosed.has('M:' + p.module)
    && (ov.pkg.get(p.id) ?? (level === 'classes' && p.role === 'touched'))).map(p => p.id));

  const classEdges: ClassEdge[] = [
    ...view.edges.map(e => ({ s: 'C:' + e.s, t: 'C:' + e.t, change: e.change, bits: e.bits, muted: e.muted })),
    ...moveLinks,
  ].filter(e => classes.has(e.s) && classes.has(e.t) && classes.get(e.s)!.pkg.visible && classes.get(e.t)!.pkg.visible);

  const rep = (c: ClassNode) => modClosed.has('M:' + c.pkg.module) ? 'M:' + c.pkg.module : open.has(c.pkg.id) ? c.id : c.pkg.id;
  const agg = new Map<string, AggEdge>();
  for (const e of classEdges) {
    const cs = classes.get(e.s)!, ct = classes.get(e.t)!;
    const a = rep(cs), b = rep(ct);
    if (a === b) { if (cs.pkg === ct.pkg) cs.pkg.internal.push(e); continue; }
    let g = agg.get(a + '>' + b);
    if (!g) {
      g = { id: 'E:' + a + '>' + b, source: a, target: b, items: [], added: 0, removed: 0, same: 0, moved: 0, quiet: 0,
        total: 0, style: 'same', labelParts: [] };
      agg.set(a + '>' + b, g);
    }
    g.items.push(e);
    if (e.change === 'moved') g.moved++;
    else if (e.muted && !showMoves) g.quiet++;
    else g[e.change]++;
  }
  const isClass = (id: string) => id.startsWith('C:') || id.startsWith('G:');
  for (const g of agg.values()) {
    g.total = g.items.length;
    g.style = g.added && g.removed ? 'mixed' : g.added ? 'added' : g.removed ? 'removed'
      : g.same ? 'same' : g.moved ? 'moved' : 'quiet';
    // Count labels only where a box stands for more than one class.
    if ((!isClass(g.source) || !isClass(g.target)) && (g.total > 1 || g.style !== 'same')) {
      if (g.added) g.labelParts.push(['+' + g.added, 'added']);
      if (g.removed) g.labelParts.push(['−' + g.removed, 'removed']);
      if (g.same + g.quiet) g.labelParts.push([String(g.same + g.quiet), 'same']);
      if (g.moved) g.labelParts.push([g.moved > 1 ? g.moved + ' moved' : 'moved', 'moved']);
    }
  }
  return { view, classes, pkgs, mods, visPkgs, classEdges, edges: [...agg.values()], autoLevel, level, open, modClosed };
}
