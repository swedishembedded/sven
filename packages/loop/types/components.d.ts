// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// The components return React elements; under preact/compat they are
// Preact elements.

import type { ReactElement } from "react";

import type { MessageDestinationValue, NodeState, NodeStatus, RevisionDiff, RunState } from "./index.js";
import type { PlanNode, PlanView } from "./plan-view.js";

export const LAYOUT: Readonly<{
  margin: number;
  nodeWidth: number;
  nodeHeight: number;
  gap: number;
  loopHeader: number;
  loopPadding: number;
  dataLane: number;
}>;

export interface LaidOutNode {
  id: string;
  kind: PlanNode["kind"];
  x: number;
  y: number;
  width: number;
  height: number;
  depth: number;
  loop: boolean;
  collapsed: boolean;
  /** The checks, repair and publication drawn on the node. */
  chips: string[];
}

export interface LaidOutEdge {
  from: string;
  to: string;
  kind: "execution" | "data";
  label: string;
  /** An SVG path. */
  path: string;
}

export function layoutPlan(
  view: PlanView,
  options?: { expanded?: string[] },
): { nodes: LaidOutNode[]; edges: LaidOutEdge[]; width: number; height: number };

/** The status words; what is left out stays English. */
export type StatusLabels = Partial<Record<NodeStatus, string>>;

/** The words of the graph; what is left out stays English. */
export interface GraphLabels {
  status?: StatusLabels;
  /** By node kind, as drawn on the second line of a node. */
  kinds?: Partial<Record<PlanNode["kind"], string>>;
  start?: { name: string; detail: string };
  end?: { name: string; detail: string };
  closed?: string;
  attempt?: (attempts: number) => string;
  done?: (items: number) => string;
}

/** The words of the node inspector; what is left out stays English. */
export interface InspectorLabels {
  nothing?: string;
  kind?: string;
  path?: string;
  digest?: string;
  attempts?: string;
  item?: string;
  itemsDone?: string;
  reason?: string;
  change?: string;
  status?: StatusLabels;
  changes?: Partial<Record<"added" | "changed", string>>;
}

/** The words of the revision difference; what is left out stays English. */
export interface DiffLabels {
  added?: string;
  removed?: string;
  changed?: string;
  unchanged?: string;
  /** A group's heading, from its name and how many tasks it holds. */
  heading?: (label: string, count: number) => string;
}

export function StatusBadge(props: { status?: NodeStatus; labels?: StatusLabels }): ReactElement;

export function LoopGraph(props: {
  view: PlanView;
  runState?: RunState;
  diff?: RevisionDiff;
  selected?: string;
  /** Open loops; without it the graph keeps that state itself. */
  expanded?: string[];
  onSelect?: (id: string) => void;
  onToggle?: (id: string) => void;
  labels?: GraphLabels;
}): ReactElement;

export function NodeInspector(props: {
  node?: PlanNode;
  state?: NodeState;
  change?: "added" | "changed";
  labels?: InspectorLabels;
}): ReactElement;

export function RevisionDiffView(props: { diff: RevisionDiff; onSelect?: (id: string) => void; labels?: DiffLabels }): ReactElement;

export function MessageDestination(props: {
  value: MessageDestinationValue;
  /** Whether a run is running; the running step can be chosen only then. */
  running?: boolean;
  onChange?: (destination: MessageDestinationValue) => void;
  name?: string;
  labels?: Partial<Record<MessageDestinationValue | "legend", string>>;
}): ReactElement;
