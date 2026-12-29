// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for drawing long-running agent
// programs so people can follow and change them for its clients. If your
// team needs expertise in user interfaces for agent workflows then you can
// procure our services by sending an email to info@swedishembedded.com.
//
// The rendering components of a loop. They are presentational: data in
// (a plan view, a run state, a revision diff), callbacks out; they fetch
// nothing and know nothing of who is signed in. They use only React's
// element and hook API, so a Preact application uses them unchanged by
// resolving `react` to `preact/compat`. Class names and sizes follow the
// visual specification in the package README; `styles.css` draws them.

import { createElement as h, Fragment, useState } from "react";

import { LAYOUT, layoutPlan } from "./layout.js";

export { LAYOUT, layoutPlan };

// Every word the components draw has an English default. A host in another
// language gives its own words in the `labels` prop of the component; what it
// leaves out stays English.
const STATUS_LABELS = {
  pending: "Pending",
  running: "Running",
  passed: "Passed",
  failed: "Failed",
  retrying: "Retrying",
  stopped: "Stopped",
};

/** A node's or run's status as a badge. `labels` names the statuses. */
export function StatusBadge({ status = "pending", labels }) {
  return h(
    "span",
    { className: `sven-loop-badge sven-loop-status-${status}`, "data-status": status },
    labels?.[status] ?? STATUS_LABELS[status] ?? status,
  );
}

const changeOf = (diff, id) => {
  if (!diff) return undefined;
  if (diff.added?.includes(id)) return "added";
  if (diff.changed?.includes(id)) return "changed";
  return undefined;
};

/**
 * The loop graph. `view` is a plan view, `runState` a projected run (or
 * none), `diff` a revision diff to mark added and changed tasks, `selected`
 * the selected node id. `expanded` lists the open loops; without it the
 * graph keeps that state itself. `onSelect(id)` and `onToggle(id)` report
 * clicks. `labels` gives the graph's words in the host's language:
 * `status` (by status), `kinds` (by node kind), `start` and `end` (each
 * `{ name, detail }`), `closed`, `attempt(n)` and `done(n)`.
 */
export function LoopGraph({ view, runState, diff, selected, expanded, onSelect, onToggle, labels = {} }) {
  const statusLabel = (status) => labels.status?.[status] ?? STATUS_LABELS[status] ?? status;
  const words = { ...labels, ends: { $start: labels.start, $success: labels.end } };
  const [ownExpanded, setOwnExpanded] = useState([]);
  const open = expanded ?? ownExpanded;
  const layout = layoutPlan(view, { expanded: open });
  const statusOf = (id) => runState?.nodes?.[id]?.status ?? "pending";
  const toggle = (id) => {
    if (expanded === undefined) {
      setOwnExpanded(open.includes(id) ? open.filter((e) => e !== id) : [...open, id]);
    }
    onToggle?.(id);
  };
  const edges = layout.edges.map((edge) =>
    h("path", {
      key: `${edge.kind}:${edge.from}:${edge.to}:${edge.label}`,
      className: `sven-loop-edge sven-loop-edge-${edge.kind}`,
      d: edge.path,
      "data-from": edge.from,
      "data-to": edge.to,
    }),
  );
  // Loops first, so the boxes of their bodies are drawn on top.
  const ordered = [...layout.nodes].sort((a, b) => a.depth - b.depth);
  const nodes = ordered.map((node) => {
    const state = runState?.nodes?.[node.id];
    const status = statusOf(node.id);
    const children = [
      h("rect", { key: "box", className: "sven-loop-box", width: node.width, height: node.height, rx: 8 }),
      h("text", { key: "name", className: "sven-loop-name", x: 12, y: 22 }, words.ends[node.id]?.name ?? END_NAMES[node.id]?.name ?? node.id),
      h(
        "text",
        { key: "detail", className: "sven-loop-detail", x: 12, y: 42 },
        detail(node, state, statusLabel(status), words),
      ),
      ...node.chips.map((chip, index) =>
        h(
          "circle",
          {
            key: chip,
            className: `sven-loop-chip sven-loop-status-${statusOf(chip)}`,
            "data-chip": chip,
            cx: node.width - 14 - index * 14,
            cy: 14,
            r: 5,
          },
          h("title", null, `${chip}: ${statusLabel(statusOf(chip))}`),
        ),
      ),
    ];
    if (node.loop) {
      children.push(
        h(
          "g",
          {
            key: "toggle",
            className: "sven-loop-toggle",
            "data-toggle": node.id,
            role: "button",
            "aria-expanded": String(!node.collapsed),
            transform: `translate(${node.width - 28}, ${LAYOUT.nodeHeight - 26})`,
            onClick: (event) => {
              event.stopPropagation();
              toggle(node.id);
            },
          },
          h("rect", { width: 20, height: 20, rx: 4 }),
          h("text", { x: 10, y: 15, textAnchor: "middle" }, node.collapsed ? "+" : "−"),
        ),
      );
    }
    return h(
      "g",
      {
        key: node.id,
        "data-node": node.id,
        "data-status": status,
        "data-kind": node.kind,
        "data-change": changeOf(diff, node.id),
        "data-selected": node.id === selected ? "true" : undefined,
        className: `sven-loop-node sven-loop-status-${status}`,
        transform: `translate(${node.x}, ${node.y})`,
        onClick: () => onSelect?.(node.id),
      },
      ...children,
    );
  });
  return h(
    "svg",
    {
      className: "sven-loop-graph",
      viewBox: `0 0 ${layout.width} ${layout.height}`,
      width: layout.width,
      height: layout.height,
      role: "img",
      "aria-label": view.name,
    },
    h(
      "defs",
      null,
      h(
        "marker",
        { id: "sven-loop-arrow", viewBox: "0 0 8 8", refX: 8, refY: 4, markerWidth: 8, markerHeight: 8, orient: "auto" },
        h("path", { d: "M0,0 L8,4 L0,8 z" }),
      ),
    ),
    h("g", { className: "sven-loop-nodes" }, ...nodes),
    h("g", { className: "sven-loop-edges" }, ...edges),
  );
}

/** The ends of the graph as a person reads them: their ids are sven's own. */
const END_NAMES = {
  $start: { name: "Start", detail: "the run begins" },
  $success: { name: "End", detail: "the run is done" },
};

/** The second line of a node: its kind and what the run did there. */
function detail(node, state, statusLabel, labels) {
  const parts = [labels.ends[node.id]?.detail ?? END_NAMES[node.id]?.detail ?? labels.kinds?.[node.kind] ?? node.kind.replace("_", " ")];
  if (node.loop && node.collapsed) parts.push(labels.closed ?? "closed");
  if (state) {
    parts.push(statusLabel);
    if (state.attempts > 1) parts.push(labels.attempt?.(state.attempts) ?? `attempt ${state.attempts}`);
    if (state.items_completed) parts.push(labels.done?.(state.items_completed) ?? `${state.items_completed} done`);
    if (state.item) parts.push(state.item);
  }
  return parts.join(" · ");
}

/**
 * What one node is: its kind, where it is written, its digest, its
 * definition and what the run did there. `change` marks it added or
 * changed by a revision. `labels` gives the words in the host's language:
 * `nothing`, the row names `kind`, `path`, `digest`, `attempts`, `item`,
 * `itemsDone`, `reason` and `change`, the status words as `status`, and the
 * kinds of change as `changes` (`added`, `changed`).
 */
export function NodeInspector({ node, state, change, labels = {} }) {
  if (!node) return h("div", { className: "sven-loop-inspector sven-loop-empty" }, labels.nothing ?? "Nothing selected");
  const rows = [
    [labels.kind ?? "Kind", node.kind],
    [labels.path ?? "Path", node.source?.path],
    [labels.digest ?? "Digest", node.digest?.slice(0, 12)],
    [labels.attempts ?? "Attempts", state?.attempts || undefined],
    [labels.item ?? "Item", state?.item],
    [labels.itemsDone ?? "Items done", state?.items_completed || undefined],
    [labels.reason ?? "Reason", state?.reason],
    [labels.change ?? "Change", change === undefined ? undefined : (labels.changes?.[change] ?? change)],
  ].filter(([, value]) => value !== undefined && value !== null && value !== "");
  return h(
    "section",
    { className: "sven-loop-inspector", "data-node": node.id },
    h("header", null, h("h3", null, node.id), h(StatusBadge, { status: state?.status ?? "pending", labels: labels.status })),
    h(
      "dl",
      null,
      ...rows.map(([label, value]) => h(Fragment, { key: label }, h("dt", null, label), h("dd", null, String(value)))),
    ),
    node.definition ? h("pre", { className: "sven-loop-definition" }, JSON.stringify(node.definition, null, 2)) : null,
  );
}

const CHANGE_KINDS = [
  ["added", "Added"],
  ["removed", "Removed"],
  ["changed", "Changed"],
  ["unchanged", "Unchanged"],
];

/**
 * The difference between two revisions, task by task; `onSelect(id)` on a
 * click. `labels` names the groups (`added`, `removed`, `changed`,
 * `unchanged`) and `heading(label, count)` writes a group's heading.
 */
export function RevisionDiffView({ diff, onSelect, labels = {} }) {
  return h(
    "section",
    { className: "sven-loop-diff" },
    ...CHANGE_KINDS.filter(([kind]) => diff[kind]?.length).map(([kind, label]) =>
      h(
        "div",
        { key: kind, className: `sven-loop-diff-${kind}` },
        h("h4", null, labels.heading?.(labels[kind] ?? label, diff[kind].length) ?? `${labels[kind] ?? label} (${diff[kind].length})`),
        h(
          "ul",
          null,
          ...diff[kind].map((id) =>
            h(
              "li",
              { key: id, "data-change": kind },
              h("button", { type: "button", onClick: () => onSelect?.(id) }, id),
            ),
          ),
        ),
      ),
    ),
  );
}

const DESTINATIONS = [
  ["running_step", "The running step"],
  ["discussion", "Discussion only"],
];

/**
 * Where a message goes (UI-5): to the running step (only while a run is
 * running), or as discussion only. A change of the plan is an edit, not a
 * destination.
 * `onChange(destination)` reports a choice.
 */
export function MessageDestination({ value, running = false, onChange, name = "sven-loop-destination", labels = {} }) {
  return h(
    "fieldset",
    { className: "sven-loop-destination" },
    h("legend", null, labels.legend ?? "Send to"),
    ...DESTINATIONS.map(([destination, label]) =>
      h(
        "label",
        { key: destination, "data-destination": destination },
        h("input", {
          type: "radio",
          name,
          value: destination,
          checked: value === destination,
          disabled: destination === "running_step" && !running,
          onChange: () => onChange?.(destination),
        }),
        labels[destination] ?? label,
      ),
    ),
  );
}
