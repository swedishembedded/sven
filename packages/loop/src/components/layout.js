// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for drawing long-running agent
// programs so people can follow and change them for its clients. If your
// team needs expertise in graph visualisation of workflows then you can
// procure our services by sending an email to info@swedishembedded.com.
//
// The hierarchical layout of a plan view: a pure function from the view
// and the set of opened loops to boxes and edge paths, so every rendering
// draws the same picture. Tasks run top to bottom in the order a run
// reaches them; an opened loop is a box around its body; a closed loop is
// one node however many items it has (UI-4). A task's checks, repair and
// publication are chips on its node, not nodes of their own.

const TASK_KINDS = new Set(["agent", "model", "use", "command", "for_each", "until"]);
const LOOP_KINDS = new Set(["for_each", "until"]);

/** Sizes in CSS pixels; the visual specification (README) names them. */
export const LAYOUT = Object.freeze({
  margin: 24,
  nodeWidth: 280,
  nodeHeight: 56,
  gap: 28,
  loopHeader: 44,
  loopPadding: 16,
  dataLane: 56,
});

const drawable = (node) => node && (TASK_KINDS.has(node.kind) || node.kind === "start" || node.kind === "success");

/**
 * Lays out `view`. `expanded` lists the loops that are open. Returns
 * `{nodes, edges, width, height}`: each node `{id, kind, x, y, width,
 * height, depth, loop, collapsed, chips}`, each edge `{from, to, kind:
 * "execution" | "data", label, path}` with an SVG path.
 */
export function layoutPlan(view, { expanded = [] } = {}) {
  const open = new Set(expanded);
  const byId = new Map(view.nodes.map((node) => [node.id, node]));
  const body = (node) => (LOOP_KINDS.has(node.kind) ? (node.children ?? []).map((id) => byId.get(id)).filter(drawable) : []);
  const placed = [];
  const shown = new Map();

  const place = (node, x, width, y, depth) => {
    const children = body(node);
    const loop = children.length > 0;
    const collapsed = loop && !open.has(node.id);
    const record = {
      id: node.id,
      kind: node.kind,
      x,
      y,
      width,
      height: LAYOUT.nodeHeight,
      depth,
      loop,
      collapsed,
      chips: (node.children ?? []).filter((id) => !drawable(byId.get(id))),
    };
    placed.push(record);
    if (loop && !collapsed) {
      let inner = y + LAYOUT.loopHeader;
      for (const child of children) {
        inner = place(child, x + LAYOUT.loopPadding, width - 2 * LAYOUT.loopPadding, inner, depth + 1) + LAYOUT.gap;
      }
      record.height = inner - LAYOUT.gap + LAYOUT.loopPadding - y;
    }
    return y + record.height;
  };

  let y = LAYOUT.margin;
  for (const node of view.nodes.filter((n) => !n.parent && drawable(n))) {
    y = place(node, LAYOUT.margin, LAYOUT.nodeWidth, y, 0) + LAYOUT.gap;
  }
  for (const record of placed) shown.set(record.id, record);

  // Every node of the view is drawn as itself or as the nearest node that
  // is drawn and holds it: a check as its task, a closed loop's body as the
  // loop.
  const drawnAs = (id) => {
    let target = null;
    for (let at = byId.get(id); at; at = at.parent ? byId.get(at.parent) : null) {
      if (shown.has(at.id) && (target === null || shown.get(at.id).collapsed)) target = at.id;
    }
    return target;
  };

  const edges = [];
  const seen = new Set();
  const add = (from, to, kind, label) => {
    const [a, b] = [drawnAs(from), drawnAs(to)];
    const key = `${kind}|${a}|${b}|${label}`;
    if (!a || !b || a === b || seen.has(key)) return;
    seen.add(key);
    edges.push({ from: a, to: b, kind, label, path: route(shown.get(a), shown.get(b), kind) });
  };
  for (const edge of view.edges ?? []) add(edge.from, edge.to, "execution", edge.label ?? "");
  for (const binding of view.bindings ?? []) {
    if (byId.has(binding.from) && byId.has(binding.to)) add(binding.from, binding.to, "data", binding.path);
  }

  return {
    nodes: placed,
    edges,
    width: LAYOUT.margin * 2 + LAYOUT.nodeWidth + LAYOUT.dataLane,
    height: y - LAYOUT.gap + LAYOUT.margin,
  };
}

/**
 * The SVG path of an edge. Execution runs down the left of the column
 * (straight when forward, curving back on the left), data curves on the
 * right, so the two never share a line.
 */
function route(from, to, kind) {
  if (kind === "data") {
    const [sx, sy] = [from.x + from.width, from.y + LAYOUT.nodeHeight / 2];
    const [tx, ty] = [to.x + to.width, to.y + LAYOUT.nodeHeight / 2];
    const bend = Math.max(sx, tx) + LAYOUT.dataLane * 0.8;
    return `M${sx},${sy} C${bend},${sy} ${bend},${ty} ${tx},${ty}`;
  }
  const sx = from.x + 24;
  const tx = to.x + 24;
  if (to.y > from.y && to.y < from.y + from.height) {
    // Into the body of an opened loop, from its header.
    return `M${sx},${from.y + LAYOUT.nodeHeight} L${sx},${to.y - LAYOUT.gap / 2} L${tx},${to.y}`;
  }
  if (to.y >= from.y + from.height) {
    return `M${sx},${from.y + from.height} L${tx},${to.y}`;
  }
  const bend = Math.min(from.x, to.x) - 16;
  const [sy, ty] = [from.y + LAYOUT.nodeHeight / 2, to.y + LAYOUT.nodeHeight / 2];
  return `M${from.x},${sy} C${bend},${sy} ${bend},${ty} ${to.x},${ty}`;
}
