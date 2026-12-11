// Draws the architecture map as SVG: module boxes, package cards (one square per class), class pills, and the edge
// routes that ELK returns. d3-zoom gives pan and zoom.
import { select } from 'd3-selection';
import type { Selection } from 'd3-selection';
import { zoom as d3zoom, zoomIdentity, zoomTransform } from 'd3-zoom';
import type { ZoomBehavior, ZoomTransform } from 'd3-zoom';
import 'd3-transition';
import type { AggEdge, ClassNode, Graph, ModNode } from './graph';
import { BAR_KEYS, summaryText } from './describe';
import type { Box, Layout, Point } from './layout';
import { DOT, DOT_GAP, classLabel, modLine, pkgCardSize } from './layout';
import { abbrev, fitText, textW } from './text';

export type Picked = { kind: 'mod' | 'pkg' | 'class' | 'edge'; id: string } | null;
export interface MapHandlers {
  togglePkg(id: string): void;
  toggleMod(id: string): void;
  pick(p: Picked): void;
  picked(): Picked;
  moduleTitle(mi: number): string;
  /** The user zoomed or panned this map (the split view moves the other map along). */
  zoomed?(t: ZoomTransform): void;
  /** The pointer is over this box or edge, or over none (the split view highlights the same id in the other map). */
  hovered?(id: string | null): void;
}
type G = Selection<SVGGElement, unknown, null, undefined>;
type Datum = { id: string };

export function createMap(svgEl: SVGSVGElement, h: MapHandlers, animations: boolean) {
  const ANIM = animations ? 240 : 0;
  const svg = select<SVGSVGElement, unknown>(svgEl);
  const defs = svg.append('defs');
  for (const k of ['added', 'removed', 'same', 'moved', 'mixed', 'quiet']) {
    defs.append('marker').attr('id', 'arrow-' + k).attr('class', 'arrow arrow-' + k).attr('viewBox', '0 0 10 10')
      .attr('refX', 9).attr('refY', 5).attr('markerWidth', 9).attr('markerHeight', 9)
      .attr('markerUnits', 'userSpaceOnUse').attr('orient', 'auto')
      .append('path').attr('d', 'M0,0.8 L9.5,5 L0,9.2 z');
  }
  const viewport = svg.append('g').attr('class', 'viewport');
  const zoom: ZoomBehavior<SVGSVGElement, unknown> = d3zoom<SVGSVGElement, unknown>().scaleExtent([0.08, 3])
    .on('zoom', e => {
      viewport.attr('transform', (e.transform as ZoomTransform).toString());
      if (e.sourceEvent) h.zoomed?.(e.transform as ZoomTransform);
    });
  svg.call(zoom).on('dblclick.zoom', null);
  svg.on('click', e => { if (e.target === svgEl) h.pick(null); });

  let graph: Graph | null = null;
  let lay: Layout | null = null;
  let prev = new Map<string, Box>();

  function setTransform(t: ZoomTransform, animated: boolean) {
    if (animated && ANIM) svg.transition().duration(ANIM).call(zoom.transform, t);
    else svg.call(zoom.transform, t);
  }
  function fit(animated = true) {
    if (!lay) return;
    const W = svgEl.clientWidth, H = svgEl.clientHeight, pad = 28;
    if (!W || !H || !lay.width) return;
    const k = Math.min((W - 2 * pad) / lay.width, (H - 2 * pad) / lay.height, 1.15);
    setTransform(zoomIdentity.translate((W - lay.width * k) / 2, Math.max(pad, (H - lay.height * k) / 2)).scale(k), animated);
  }
  /** After a package opens, move the view just enough to show all of it. */
  function ensureVisible(b: Box | undefined) {
    if (!b) return;
    const t = zoomTransform(svgEl);
    const W = svgEl.clientWidth, H = svgEl.clientHeight, pad = 24;
    let k = t.k;
    if (b.w * k > W - 2 * pad || b.h * k > H - 2 * pad) k = Math.min((W - 2 * pad) / b.w, (H - 2 * pad) / b.h);
    const sx1 = t.x + b.x * k, sy1 = t.y + b.y * k, sx2 = sx1 + b.w * k, sy2 = sy1 + b.h * k;
    let dx = 0, dy = 0;
    if (k !== t.k) { dx = W / 2 - (sx1 + sx2) / 2; dy = H / 2 - (sy1 + sy2) / 2; }
    else {
      if (sx1 < pad) dx = pad - sx1; else if (sx2 > W - pad) dx = W - pad - sx2;
      if (sy1 < pad) dy = pad - sy1; else if (sy2 > H - pad) dy = H - pad - sy2;
    }
    if (dx || dy || k !== t.k) setTransform(zoomIdentity.translate(t.x + dx, t.y + dy).scale(k), true);
  }

  /** Draws a new graph. With `anchorId`, that box stays where it was on the screen. */
  function render(g: Graph, l: Layout, anchorId?: string) {
    graph = g; lay = l;
    const animate = ANIM > 0 && prev.size > 0;
    const t0 = zoomTransform(svgEl);
    let target: ZoomTransform | undefined;
    if (anchorId && prev.has(anchorId) && l.pos.has(anchorId)) {
      const a = prev.get(anchorId)!, b = l.pos.get(anchorId)!;
      target = t0.translate(a.x - b.x, a.y - b.y);
    }
    draw(animate);
    prev = new Map(l.pos);
    if (target) {
      setTransform(target, true);
      window.setTimeout(() => ensureVisible(l.pos.get(anchorId!)), ANIM + 20);
    } else fit(false);
  }
  /** Forget the old positions, so the next render fits the view and does not animate. */
  function reset() { prev = new Map(); }

  function draw(animate: boolean) {
    const g = graph!, { pos, routes, labels } = lay!;
    viewport.selectAll('*').remove();
    const layer = (cls: string) => viewport.append('g').attr('class', cls) as unknown as G;
    const gMods = layer('modules'), gOpen = layer('open-pkgs'), gEdges = layer('edges'), gModTitles = layer('mod-titles');
    const gCards = layer('pkgs'), gClasses = layer('classes'), gLabels = layer('elabels');

    const from = (id: string) => prev.get(id);
    const place = (sel: G, id: string) => {
      const p = pos.get(id)!, q = from(id);
      if (!animate || !q) { sel.attr('transform', `translate(${p.x},${p.y})`); return; }
      sel.attr('transform', `translate(${q.x},${q.y})`).transition().duration(ANIM).attr('transform', `translate(${p.x},${p.y})`);
    };
    const sized = (sel: G, cls: string, id: string, rx: number) => {
      const p = pos.get(id)!, q = animate ? from(id) : undefined;
      const r = sel.append('rect').attr('class', cls).attr('rx', rx).attr('width', (q ?? p).w).attr('height', (q ?? p).h);
      if (q) r.transition().duration(ANIM).attr('width', p.w).attr('height', p.h);
    };
    const fadeIn = (sel: G, delay = 0) => {
      if (animate) sel.style('opacity', 0).transition().delay(delay).duration(ANIM).style('opacity', null);
    };

    // Modules: open ones are boxes with a title, closed ones are cards.
    for (const m of g.mods.values()) {
      const b = pos.get(m.id);
      if (!b) continue;
      if (g.modClosed.has(m.id)) { drawModCard(gCards, m, b, place, fadeIn); continue; }
      const box = gMods.append('g').attr('class', 'module').datum<Datum>({ id: m.id }) as unknown as G;
      place(box, m.id);
      sized(box, 'mbox', m.id, 12);
      box.append('title').text(h.moduleTitle(m.mi));
      const tg = gModTitles.append('g') as unknown as G;
      place(tg, m.id);
      const t = tg.append('text').attr('x', 12).attr('y', 19);
      t.append('tspan').attr('class', 'mod-name').text(fitText(m.short, 12, 700, b.w - 40));
      if (textW(m.short, 12, 700) + textW(m.prefix, 10.5) + 50 <= b.w) t.append('tspan').attr('class', 'mod-path').attr('dx', 7).text(m.prefix);
      const mt = tg.append('g').attr('class', 'toggle mod-toggle').attr('transform', `translate(${b.w - 16},15)`)
        .on('click', e => { e.stopPropagation(); h.toggleMod(m.id); });
      mt.append('circle').attr('r', 6.5);
      mt.append('path').attr('d', 'M-3,0 H3');
      mt.append('title').text('Collapse the module');
    }

    // Packages
    for (const p of g.visPkgs) {
      const b = pos.get(p.id);
      if (!b) continue;
      const open = g.open.has(p.id);
      const card = (open ? gOpen : gCards).append('g').datum<Datum>({ id: p.id })
        .attr('class', `pkg role-${p.role} ${open ? 'open' : 'closed'}`)
        .on('click', e => { e.stopPropagation(); h.togglePkg(p.id); })
        .on('mouseenter', () => over(p.id)).on('mouseleave', () => over(null)) as unknown as G;
      place(card, p.id);
      sized(card, 'card', p.id, open ? 10 : 8);
      card.append('text').attr('class', 'pkg-name').attr('x', 10).attr('y', 17).text(fitText(p.short, 12.5, 650, b.w - 40));
      const tg = card.append('g').attr('class', 'toggle').attr('transform', `translate(${b.w - 15},13)`);
      tg.append('circle').attr('r', 6.5);
      tg.append('path').attr('d', open ? 'M-3,0 H3' : 'M-3,0 H3 M0,-3 V3');
      if (open) {
        if (p.prefix) card.append('text').attr('class', 'pkg-prefix').attr('x', 11).attr('y', 31).text(abbrev(p.prefix, 10, b.w - 22));
        card.append('text').attr('class', 'pkg-sum').attr('x', 11).attr('y', 44).text(fitText(summaryText(p.counts), 10, 400, b.w - 22));
      } else {
        const perRow = pkgCardSize(p).perRow;
        const dots = card.append('g').attr('transform', 'translate(10,25)') as unknown as G;
        p.classes.forEach((c, i) => drawDot(dots, c, (i % perRow) * (DOT + DOT_GAP), Math.floor(i / perRow) * (DOT + DOT_GAP)));
      }
      card.append('title').text(`${p.name}\n${summaryText(p.counts)}\nClick to ${open ? 'close' : 'open'}`);
      if (!prev.has(p.id)) fadeIn(card);
    }

    // Edges along the ELK routes. With many edges, counts on unchanged ones show only on hover.
    svg.classed('dense', g.edges.length > 40);
    for (const e of g.edges) {
      const r = routes.get(e.id);
      if (!r || r.pts.length < 2) continue;
      const d = roundedPath(r.pts);
      const w = e.total > 1 ? Math.min(6, 1.4 + 1.15 * Math.log2(e.total)) : 1.4;
      const eg = gEdges.append('g').datum<AggEdge>(e).attr('class', `edge s-${e.style}`)
        .on('click', ev => { ev.stopPropagation(); h.pick({ kind: 'edge', id: e.id }); })
        .on('mouseenter', () => over(e.id)).on('mouseleave', () => over(null)) as unknown as G;
      eg.append('path').attr('class', 'hit').attr('d', d);
      eg.append('path').attr('class', 'line').attr('d', d).style('stroke-width', w).attr('marker-end', `url(#arrow-${e.style})`);
      if (e.style === 'mixed') eg.append('path').attr('class', 'line2').attr('d', d).style('stroke-width', w);
      eg.append('title').text(edgeTitle(g, e));
      fadeIn(eg, ANIM * 0.6);
      const label = labels.get(e.id);
      if (!label) continue;
      const lb = label.box;
      const lg = gLabels.append('g').datum<AggEdge>(e).attr('class', 'elabel' + (label.quiet ? ' quiet' : ''))
        .attr('transform', `translate(${lb.x},${lb.y})`)
        .on('click', ev => { ev.stopPropagation(); h.pick({ kind: 'edge', id: e.id }); })
        .on('mouseenter', () => over(e.id)).on('mouseleave', () => over(null)) as unknown as G;
      lg.append('rect').attr('width', lb.w).attr('height', lb.h).attr('rx', 7.5).attr('class', 's-' + e.style);
      const t = lg.append('text').attr('x', 5).attr('y', 11);
      e.labelParts.forEach(([txt, k], i) => {
        if (i) t.append('tspan').attr('class', 't-sep').attr('dx', 3).text('·');
        t.append('tspan').attr('class', 't-' + k).attr('dx', i ? 3 : 0).text(txt);
      });
      fadeIn(lg, ANIM * 0.6);
    }

    // Classes in open packages
    for (const p of g.visPkgs) {
      if (!g.open.has(p.id)) continue;
      for (const c of p.classes) {
        const b = pos.get(c.id);
        if (!b) continue;
        const cg = gClasses.append('g').datum<Datum>({ id: c.id })
          .attr('class', `cls r-${c.role} k-${c.key}${c.t.test ? ' test' : ''}`)
          .on('click', e => { e.stopPropagation(); h.pick({ kind: 'class', id: c.id }); })
          .on('mouseenter', () => over(c.id)).on('mouseleave', () => over(null)) as unknown as G;
        const q = prev.get(c.id) ?? prev.get(p.id);
        if (animate && q) {
          cg.attr('transform', `translate(${prev.has(c.id) ? q.x : q.x + 10},${prev.has(c.id) ? q.y : q.y + 40})`)
            .style('opacity', prev.has(c.id) ? 1 : 0)
            .transition().duration(ANIM).attr('transform', `translate(${b.x},${b.y})`).style('opacity', 1);
        } else cg.attr('transform', `translate(${b.x},${b.y})`);
        cg.append('rect').attr('class', 'body').attr('width', b.w).attr('height', b.h).attr('rx', c.t.test ? 3 : b.h / 2);
        cg.append('text').attr('x', b.w / 2).attr('y', b.h / 2 + 4).attr('text-anchor', 'middle').text(classLabel(c));
        cg.append('title').text(`${c.t.fqn}`);
      }
    }
    applyPicked();
  }

  function drawModCard(layerSel: G, m: ModNode, b: Box, place: (s: G, id: string) => void, fadeIn: (s: G) => void) {
    const g = layerSel.append('g').datum<Datum>({ id: m.id }).attr('class', `pkg modcard closed role-${m.role}`)
      .on('click', e => { e.stopPropagation(); h.toggleMod(m.id); })
      .on('mouseenter', () => over(m.id)).on('mouseleave', () => over(null)) as unknown as G;
    place(g, m.id);
    g.append('rect').attr('class', 'card').attr('rx', 10).attr('width', b.w).attr('height', b.h);
    g.append('text').attr('class', 'mod-card-name').attr('x', 12).attr('y', 20).text(fitText(m.short, 13, 700, b.w - 44));
    g.append('text').attr('class', 'pkg-sum mod-sum').attr('x', 12).attr('y', 36).text(modLine(m));
    // Stacked bar: one segment per kind, width by count.
    const total = BAR_KEYS.reduce((s, k) => s + (m.counts[k] ?? 0), 0) || 1;
    let x = 12;
    const bw = b.w - 24;
    for (const k of BAR_KEYS) {
      const n = m.counts[k] ?? 0;
      if (!n) continue;
      const w = Math.max(3, bw * n / total);
      g.append('rect').attr('class', `dot bar k-${k}`).attr('x', x).attr('y', 46).attr('width', Math.max(1, w - 1.5))
        .attr('height', 9).attr('rx', 2);
      x += w;
    }
    const tg = g.append('g').attr('class', 'toggle').attr('transform', `translate(${b.w - 16},15)`);
    tg.append('circle').attr('r', 6.5);
    tg.append('path').attr('d', 'M-3,0 H3 M0,-3 V3');
    g.append('title').text(`${h.moduleTitle(m.mi)}\n${summaryText(m.counts)}\nClick to open`);
    if (!prev.has(m.id)) fadeIn(g);
  }

  function drawDot(g: G, c: ClassNode, x: number, y: number) {
    const r = g.append('rect').attr('x', x).attr('y', y).attr('width', DOT).attr('height', DOT)
      .attr('rx', c.t.test ? 0.5 : 2.2).attr('class', `dot k-${c.key}`);
    if (c.t.test) r.attr('transform', `rotate(45 ${x + DOT / 2} ${y + DOT / 2})`);
  }

  // ---------- hover and pick ----------
  function idsFor(id: string): Set<string> {
    const ids = new Set([id]);
    if (graph && id.startsWith('P:') && graph.open.has(id)) for (const c of graph.pkgs.get(id)!.classes) ids.add(c.id);
    return ids;
  }
  function highlight(hl: { nodes: Set<string>; edges: Set<string> } | null) {
    svg.classed('hovering', !!hl);
    viewport.selectAll<SVGGElement, Datum>('.pkg, .cls').classed('hl', d => !!hl && hl.nodes.has(d.id));
    viewport.selectAll<SVGGElement, AggEdge>('.edge, .elabel').classed('hl', d => !!hl && hl.edges.has(d.id));
  }
  function hover(id: string | null) {
    if (!graph) return;
    if (!id) { highlight(pickedHood()); return; }
    const ids = idsFor(id), nodes = new Set(ids), edges = new Set<string>();
    for (const e of graph.edges) {
      if (ids.has(e.source) || ids.has(e.target)) { edges.add(e.id); nodes.add(e.source); nodes.add(e.target); }
    }
    for (const n of [...nodes]) { const c = graph.classes.get(n); if (c) nodes.add(c.pkg.id); }
    highlight({ nodes, edges });
  }
  /** Highlights a box or an edge by id. An id that this map does not have dims everything: it is not here. */
  function showHover(id: string | null) {
    const e = id ? graph?.edges.find(x => x.id === id) : undefined;
    if (e) hoverEdge(e); else hover(id);
  }
  function over(id: string | null) {
    showHover(id);
    h.hovered?.(id);
  }
  /** Takes the zoom of the other map of a split view. */
  function follow(t: ZoomTransform) {
    svg.interrupt();
    svg.call(zoom.transform, t);
  }
  function hoverEdge(e: AggEdge) {
    const nodes = new Set([e.source, e.target]);
    for (const n of [e.source, e.target]) { const c = graph?.classes.get(n); if (c) nodes.add(c.pkg.id); }
    highlight({ nodes, edges: new Set([e.id]) });
  }
  function pickedHood() {
    const p = h.picked();
    if (p?.kind !== 'edge' || !graph) return null;
    const e = graph.edges.find(x => x.id === p.id);
    return e ? { nodes: new Set([e.source, e.target]), edges: new Set([e.id]) } : null;
  }
  function applyPicked() {
    const p = h.picked();
    viewport.selectAll<SVGGElement, Datum>('.pkg, .cls').classed('picked', d => p?.id === d.id);
    viewport.selectAll<SVGGElement, AggEdge>('.edge, .elabel').classed('picked', d => p?.id === d.id);
    highlight(pickedHood());
  }

  return { render, fit, reset, applyPicked, showHover, follow };
}

function roundedPath(pts: Point[], r = 6): string {
  let d = `M${pts[0].x},${pts[0].y}`;
  for (let i = 1; i < pts.length - 1; i++) {
    const p0 = pts[i - 1], p1 = pts[i], p2 = pts[i + 1];
    const d1 = Math.hypot(p1.x - p0.x, p1.y - p0.y), d2 = Math.hypot(p2.x - p1.x, p2.y - p1.y);
    const rr = Math.min(r, d1 / 2, d2 / 2);
    if (rr < 0.5) { d += ` L${p1.x},${p1.y}`; continue; }
    const a = { x: p1.x + (p0.x - p1.x) * rr / d1, y: p1.y + (p0.y - p1.y) * rr / d1 };
    const b = { x: p1.x + (p2.x - p1.x) * rr / d2, y: p1.y + (p2.y - p1.y) * rr / d2 };
    d += ` L${a.x},${a.y} Q${p1.x},${p1.y} ${b.x},${b.y}`;
  }
  const last = pts[pts.length - 1];
  return d + ` L${last.x},${last.y}`;
}

export function nameOf(g: Graph, id: string): string {
  if (id.startsWith('M:')) return g.mods.get(id)?.short ?? id;
  if (id.startsWith('P:')) return g.pkgs.get(id)?.short ?? id;
  return g.classes.get(id)?.t.name ?? id;
}
export function edgeCountText(e: AggEdge): string {
  const parts: string[] = [];
  if (e.added) parts.push(`${e.added} added`);
  if (e.removed) parts.push(`${e.removed} removed`);
  if (e.same + e.quiet) parts.push(`${e.same + e.quiet} unchanged`);
  if (e.moved) parts.push(`${e.moved} moved type`);
  return `${e.total} class dependenc${e.total === 1 ? 'y' : 'ies'}: ${parts.join(', ')}`;
}
function edgeTitle(g: Graph, e: AggEdge): string {
  return `${nameOf(g, e.source)} → ${nameOf(g, e.target)}\n${edgeCountText(e)}`;
}

