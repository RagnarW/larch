// The split view of a plan: the plan on the left, the code of its branch on the right, in one shared layout. The two
// come from two timelines (GET /api/proposal and GET /api/timeline) with their own type ids, so the code view is
// first mapped into the type ids of the plan, by module and fully qualified name.
import type { Data, NodeRole, TypeInfo, View, ViewEdge, ViewNode } from './model';

export interface Merged {
  /** The plan timeline with the types and modules of the code added at the end. */
  data: Data;
  /** A view of the code timeline, in the type ids of {@link data}. */
  remap(v: View): View;
  /** The type in {@link data} for a type id of the code timeline. */
  typeOf(codeId: number): TypeInfo;
}

export function merge(plan: Data, code: Data): Merged {
  const modules = [...plan.modules];
  const types = [...plan.types];
  const modIndex = new Map(modules.map((m, i) => [m, i]));
  const byKey = new Map(types.map(t => [plan.modules[t.module] + '|' + t.fqn, t]));
  const done = new Map<number, TypeInfo>();
  const moduleOf = (mi: number) => {
    const name = code.modules[mi];
    let i = modIndex.get(name);
    if (i === undefined) { i = modules.length; modules.push(name); modIndex.set(name, i); }
    return i;
  };
  const typeOf = (id: number): TypeInfo => {
    let t = done.get(id);
    if (t) return t;
    const c = code.types[id], key = code.modules[c.module] + '|' + c.fqn;
    t = byKey.get(key);
    if (!t) {
      t = { ...c, id: types.length, module: moduleOf(c.module) };
      types.push(t);
      byKey.set(key, t);
    }
    done.set(id, t);
    return t;
  };
  const some = (ts?: TypeInfo[]) => ts?.map(x => typeOf(x.id));
  const remap = (v: View): View => {
    const nodes = new Map<number, ViewNode>();
    for (const n of v.nodes.values()) {
      const t = typeOf(n.t.id);
      nodes.set(t.id, { ...n, t, movedFrom: n.movedFrom && typeOf(n.movedFrom.id),
        startedBy: some(n.startedBy), stoppedBy: some(n.stoppedBy) });
    }
    const edges = v.edges.map(e => ({ ...e, s: typeOf(e.s).id, t: typeOf(e.t).id }));
    return { ...v, nodes, edges };
  };
  return { data: { ...plan, modules, types }, remap, typeOf };
}

/**
 * Each view also gets the context types of the other, where it has no node for them. Context is unchanged code near
 * the change, so it exists on both sides; without this, context that one side ranks and the other does not would look
 * like a difference.
 */
export function shareContext(a: View, b: View): [View, View] {
  const add = (to: View, from: View): View => {
    const nodes = new Map(to.nodes);
    for (const [id, n] of from.nodes) if (n.role === 'context' && !nodes.has(id)) nodes.set(id, n);
    return { ...to, nodes };
  };
  return [add(a, b), add(b, a)];
}

const RANK: Record<NodeRole, number> = { touched: 0, related: 1, context: 2 };

/** All nodes and edges of two views in the same type ids. A node keeps its strongest role; an edge its change. */
export function union(a: View, b: View): View {
  const nodes = new Map(a.nodes);
  for (const [id, n] of b.nodes) {
    const m = nodes.get(id);
    if (!m || RANK[n.role] < RANK[m.role]) nodes.set(id, n);
  }
  const edges = new Map<string, ViewEdge>();
  for (const e of [...a.edges, ...b.edges]) {
    const k = e.s + '>' + e.t, f = edges.get(k);
    if (!f || (f.change === 'same' && e.change !== 'same')) edges.set(k, e);
  }
  return { spec: a.spec, nodes, edges: [...edges.values()], hiddenRelated: 0, refactorMoves: 0, testView: a.testView, unitTests: a.unitTests, untested: a.untested };
}
