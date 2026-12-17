// Layout with ELK layered, top-down, over the whole hierarchy in one run (modules → packages → classes), so a
// dependent sits above what it uses and ELK routes every edge around the boxes. Each edge is declared on the lowest
// common ancestor of its ends, as ELK expects.
import ELK from 'elkjs/lib/elk-api.js';
import elkWorkerUrl from 'elkjs/lib/elk-worker.min.js?url';
import type { ElkExtendedEdge, ElkNode } from 'elkjs/lib/elk-api';
import type { AggEdge, ClassNode, Graph, ModNode, PkgNode } from './graph';
import { changedCount, usedCount } from './graph';
import { textW } from './text';

export interface Box { x: number; y: number; w: number; h: number }
export interface Point { x: number; y: number }
export interface Route { pts: Point[] }
/** A count label: where it goes, and whether it shows only on hover (no free place, or an unchanged edge in a dense map). */
export interface Label { box: Box; quiet: boolean }
export interface Layout {
  pos: Map<string, Box>; routes: Map<string, Route>; labels: Map<string, Label>; width: number; height: number;
}

export const DOT = 9, DOT_GAP = 3;
const PKG_MIN_W = 112;
export const MOD_HEAD = 30, PKG_HEAD = 56;
const LABEL_FONT = 10.5;

export function pkgCardSize(p: PkgNode): { w: number; h: number; perRow: number } {
  const w = Math.min(260, Math.max(PKG_MIN_W, textW(p.short, 12.5, 650) + 40));
  const perRow = Math.max(1, Math.floor((w - 20 + DOT_GAP) / (DOT + DOT_GAP)));
  const rows = Math.ceil(p.classes.length / perRow);
  return { w, h: 26 + rows * (DOT + DOT_GAP) + 5, perRow };
}
export function modLine(m: ModNode): string {
  const changed = changedCount(m.counts), used = usedCount(m.counts);
  return [`${m.pkgs.length} package${m.pkgs.length === 1 ? '' : 's'}`, changed && `${changed} changed`,
    used && `${used} used`].filter(Boolean).join(' · ');
}
export function modCardSize(m: ModNode): { w: number; h: number } {
  return { w: Math.min(300, Math.max(170, textW(m.short, 13, 700) + 46, textW(modLine(m), 10.5) + 26)), h: 66 };
}
export function classLabel(c: ClassNode): string {
  return c.state === 'USE_MOVED' ? '⇄ ' + c.t.name : c.t.name;
}
export function classSize(c: ClassNode): { w: number; h: number } {
  const ctx = c.role === 'context';
  return { w: textW(classLabel(c), ctx ? 11 : 12, c.role === 'touched' ? 600 : 400) + (ctx ? 16 : 22), h: ctx ? 20 : 24 };
}
export function labelWidth(e: AggEdge): number {
  return e.labelParts.reduce((s, [t]) => s + textW(t, LABEL_FONT, 600), 10)
    + (e.labelParts.length - 1) * (6 + textW('·', LABEL_FONT, 600));
}

type Node = ElkNode & { minW?: number; edges?: ElkExtendedEdge[] };

// Each box has one exit port at the bottom and one entry port at the top, shared by all its edges. ELK then draws
// the edges of a box as one bus that splits up, which keeps the map compact and readable.
const ROOT_OPTIONS: Record<string, string> = {
  'elk.algorithm': 'layered', 'elk.direction': 'DOWN', 'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
  'elk.edgeRouting': 'ORTHOGONAL',
  'elk.layered.spacing.nodeNodeBetweenLayers': '34', 'elk.spacing.nodeNode': '18',
  'elk.spacing.edgeNode': '12', 'elk.spacing.edgeEdge': '3',
  'elk.layered.spacing.edgeNodeBetweenLayers': '4', 'elk.layered.spacing.edgeEdgeBetweenLayers': '3',
  'elk.spacing.componentComponent': '30',
  'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
  'elk.layered.nodePlacement.strategy': 'NETWORK_SIMPLEX',
  'elk.padding': '[top=10,left=10,bottom=10,right=10]',
};
const PORTS = { 'elk.portConstraints': 'FIXED_SIDE' };
const ports = (id: string) => [
  { id: id + ':out', width: 1, height: 1, layoutOptions: { 'elk.port.side': 'SOUTH' } },
  { id: id + ':in', width: 1, height: 1, layoutOptions: { 'elk.port.side': 'NORTH' } },
];

function elkGraph(g: Graph): Node {
  const parent = new Map<string, string>();
  const containers = new Map<string, Node>();
  const root: Node = { id: 'root', children: [], edges: [], layoutOptions: ROOT_OPTIONS };
  containers.set('root', root);
  const byModule = new Map<string, PkgNode[]>();
  for (const p of g.visPkgs) {
    const id = 'M:' + p.module;
    if (!byModule.has(id)) byModule.set(id, []);
    byModule.get(id)!.push(p);
  }
  const score = (ps: PkgNode[]) => ps.reduce((s, p) => s + (p.role === 'touched' ? 10 : 1), 0);
  const modOrder = [...byModule.keys()].sort((a, b) => score(byModule.get(b)!) - score(byModule.get(a)!)
    || +a.slice(2) - +b.slice(2));
  for (const mid of modOrder) {
    const m = g.mods.get(mid)!;
    parent.set(mid, 'root');
    if (g.modClosed.has(mid)) {
      const s = modCardSize(m);
      root.children!.push({ id: mid, width: s.w, height: s.h, ports: ports(mid), layoutOptions: PORTS });
      continue;
    }
    const mod: Node = { id: mid, children: [], minW: textW(m.short, 12, 700) + 50,
      layoutOptions: { 'elk.padding': `[top=${MOD_HEAD},left=12,bottom=12,right=12]` } };
    containers.set(mid, mod);
    root.children!.push(mod);
    const ps = byModule.get(mid)!.sort((a, b) => Number(b.test) - Number(a.test)
      || (a.role === 'touched' ? 0 : 1) - (b.role === 'touched' ? 0 : 1)
      || a.name.localeCompare(b.name));
    for (const p of ps) {
      parent.set(p.id, mid);
      if (g.open.has(p.id)) {
        const pn: Node = { id: p.id, children: [], minW: Math.max(textW(p.short, 12.5, 650) + 44, 150),
          layoutOptions: { 'elk.padding': `[top=${PKG_HEAD},left=12,bottom=12,right=12]` } };
        containers.set(p.id, pn);
        for (const c of p.classes) {
          const s = classSize(c);
          pn.children!.push({ id: c.id, width: s.w, height: s.h, ports: ports(c.id), layoutOptions: PORTS });
          parent.set(c.id, p.id);
        }
        mod.children!.push(pn);
      } else {
        const s = pkgCardSize(p);
        mod.children!.push({ id: p.id, width: s.w, height: s.h, ports: ports(p.id), layoutOptions: PORTS });
      }
    }
  }
  const chain = (id: string) => { const out = [id]; while (parent.has(id)) { id = parent.get(id)!; out.push(id); } return out; };
  for (const e of g.edges) {
    const cs = chain(e.source), ct = new Set(chain(e.target));
    const lca = cs.find(a => ct.has(a) && a !== e.source && a !== e.target) ?? 'root';
    const edge: ElkExtendedEdge = { id: e.id, sources: [e.source + ':out'], targets: [e.target + ':in'] };
    const c = containers.get(lca) ?? root;
    (c.edges = c.edges ?? []).push(edge);
  }
  return root;
}

// ELK runs in a Web Worker, so a large layout never blocks the page.
const elk = new ELK({ workerUrl: elkWorkerUrl });

/**
 * ELK does not keep minimum sizes of compound nodes in a hierarchical run. So: lay out once, widen the padding of each
 * compound node that came out narrower than its title, and lay out again.
 */
async function layoutWithMinWidths(graph: Node): Promise<ElkNode> {
  const compounds: Node[] = [];
  const collect = (n: Node) => { for (const ch of (n.children ?? []) as Node[]) { if (ch.minW) compounds.push(ch); collect(ch); } };
  collect(graph);
  const strip = (n: Node): ElkNode => JSON.parse(JSON.stringify(n, (k, v) => k === 'minW' ? undefined : v));
  let res = await elk.layout(strip(graph));
  const widths = new Map<string, number>();
  const walk = (n: ElkNode) => { for (const ch of n.children ?? []) { widths.set(ch.id, ch.width ?? 0); walk(ch); } };
  walk(res);
  let again = false;
  for (const c of compounds) {
    const w = widths.get(c.id);
    if (w !== undefined && w < c.minW!) {
      const extra = Math.ceil(c.minW! - w);
      c.layoutOptions!['elk.padding'] = c.layoutOptions!['elk.padding']
        .replace(/left=(\d+)/, (_, r) => 'left=' + (+r + Math.floor(extra / 2)))
        .replace(/right=(\d+)/, (_, r) => 'right=' + (+r + Math.ceil(extra / 2)));
      again = true;
    }
  }
  if (again) res = await elk.layout(strip(graph));
  return res;
}

export async function layout(g: Graph): Promise<Layout> {
  const graph = elkGraph(g);
  if (location.search.includes('debug')) {
    let pre = document.getElementById('debug');
    if (!pre) { pre = document.createElement('pre'); pre.id = 'debug'; pre.hidden = true; document.body.append(pre); }
    pre.textContent = JSON.stringify(graph);
  }
  const res = await layoutWithMinWidths(graph);
  const pos = new Map<string, Box>();
  const walk = (n: ElkNode, ox: number, oy: number) => {
    for (const ch of n.children ?? []) {
      const x = ox + (ch.x ?? 0), y = oy + (ch.y ?? 0);
      pos.set(ch.id, { x, y, w: ch.width ?? 0, h: ch.height ?? 0 });
      walk(ch, x, y);
    }
  };
  walk(res, 0, 0);
  const routes = new Map<string, Route>();
  const walkEdges = (n: ElkNode) => {
    for (const e of (n as Node).edges ?? []) {
      // Edge coordinates are relative to the edge's container.
      const cid = (e as ElkExtendedEdge & { container?: string }).container ?? n.id;
      const o = cid === 'root' ? { x: 0, y: 0 } : pos.get(cid) ?? { x: 0, y: 0 };
      const pts: Point[] = [];
      for (const s of e.sections ?? []) {
        for (const p of [s.startPoint, ...(s.bendPoints ?? []), s.endPoint]) {
          const q = { x: p.x + o.x, y: p.y + o.y };
          const last = pts[pts.length - 1];
          if (!last || Math.abs(last.x - q.x) > 0.5 || Math.abs(last.y - q.y) > 0.5) pts.push(q);
        }
      }
      routes.set(e.id, { pts });
    }
    for (const ch of n.children ?? []) walkEdges(ch);
  };
  walkEdges(res);
  return { pos, routes, labels: placeLabels(g, pos, routes), width: res.width ?? 0, height: res.height ?? 0 };
}

/** The layout of a larger graph (the union of a split view) with the count labels of {@code g}, a part of it. */
export function withLabels(g: Graph, l: Layout): Layout {
  return { ...l, labels: placeLabels(g, l.pos, l.routes) };
}

/**
 * Places count labels on the edge routes, away from boxes, box titles and other labels. Pieces near the target come
 * first, because the start of a route is often shared with the other edges of the same box.
 */
function placeLabels(g: Graph, pos: Map<string, Box>, routes: Map<string, Route>): Map<string, Label> {
  const boxes: Box[] = [];
  for (const [id, b] of pos) {
    if (id.startsWith('M:')) boxes.push(g.modClosed.has(id) ? b : { ...b, h: MOD_HEAD - 4 });
    else if (id.startsWith('P:')) boxes.push(g.open.has(id) ? { ...b, h: PKG_HEAD - 6 } : b);
    else boxes.push(b);
  }
  const hit = (a: Box, b: Box) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
  const dense = g.edges.length > 40;
  const placed: Box[] = [];
  const out = new Map<string, Label>();
  const order = g.edges.filter(e => e.labelParts.length && routes.get(e.id)?.pts.length)
    .sort((a, b) => Number(b.style !== 'same') - Number(a.style !== 'same') || b.total - a.total);
  for (const e of order) {
    const pts = routes.get(e.id)!.pts;
    const w = labelWidth(e), h = 15;
    const at = (a: Point, b: Point, t: number): Box => ({ x: a.x + (b.x - a.x) * t - w / 2, y: a.y + (b.y - a.y) * t - h / 2, w, h });
    let best: Box | null = null;
    for (let i = pts.length - 1; i > 0 && !best; i--) {
      const a = pts[i - 1], b = pts[i];
      if (Math.hypot(b.x - a.x, b.y - a.y) < 20) continue;
      for (const t of [0.5, 0.3, 0.7]) {
        const r = at(a, b, t);
        const pad = { x: r.x - 2, y: r.y - 2, w: r.w + 4, h: r.h + 4 };
        if (!boxes.some(x => hit(pad, x)) && !placed.some(x => hit(pad, x))) { best = r; break; }
      }
    }
    const quiet = !best || (dense && e.style === 'same');
    if (best && !quiet) placed.push(best);
    out.set(e.id, { box: best ?? fallbackLabel(pts, w), quiet });
  }
  return out;
}

/** For a hover-only label without a free place: the middle of the last long piece of the route. */
function fallbackLabel(pts: Point[], w: number): Box {
  let i = pts.length - 1;
  while (i > 1 && Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y) < 20) i--;
  const a = pts[i - 1], b = pts[i];
  return { x: (a.x + b.x) / 2 - w / 2, y: (a.y + b.y) / 2 - 7.5, w, h: 15 };
}
