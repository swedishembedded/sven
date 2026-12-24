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

export function StatusBadge(props: { status?: NodeStatus }): ReactElement;

export function LoopGraph(props: {
  view: PlanView;
  runState?: RunState;
  diff?: RevisionDiff;
  selected?: string;
  /** Open loops; without it the graph keeps that state itself. */
  expanded?: string[];
  onSelect?: (id: string) => void;
  onToggle?: (id: string) => void;
}): ReactElement;

export function NodeInspector(props: {
  node?: PlanNode;
  state?: NodeState;
  change?: "added" | "changed";
}): ReactElement;

export function RevisionDiffView(props: { diff: RevisionDiff; onSelect?: (id: string) => void }): ReactElement;

export function MessageDestination(props: {
  value: MessageDestinationValue;
  /** Whether a run is running; the running step can be chosen only then. */
  running?: boolean;
  onChange?: (destination: MessageDestinationValue) => void;
  name?: string;
  labels?: Partial<Record<MessageDestinationValue | "legend", string>>;
}): ReactElement;
