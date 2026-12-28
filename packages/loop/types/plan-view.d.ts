// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// The plan view (`sven-plan-view/1`), written from its JSON Schema
// (crates/harness-spec/schema/plan-view.schema.json in sven); a test holds
// every field of the schema named here.

/** A compiled revision, as clients draw it. */
export interface PlanView {
  /** Always `"sven-plan-view/1"`. */
  format: string;
  name: string;
  description?: string;
  plan_digest: string;
  /** The digest of the revision: the main document, its imports and its resources. */
  bundle_digest: string;
  /** The node a run starts in. */
  entry: string;
  inputs: Field[];
  outputs: Field[];
  variables: Field[];
  /** The top-level tasks in document order, each followed by its descendants, then the success node. */
  nodes: PlanNode[];
  edges: ExecutionEdge[];
  bindings: Binding[];
}

/** A declared input, output or variable. */
export interface Field {
  name: string;
  /** `string`, `number`, `boolean`, `json` or `file`. */
  type: string;
  /** Inputs only. */
  required?: boolean;
  description?: string;
}

export type NodeKind =
  | "agent"
  | "model"
  | "use"
  | "command"
  | "for_each"
  | "until"
  | "check"
  | "person"
  | "repair"
  | "publish"
  | "start"
  | "success";

/** One unit of the graph. */
export interface PlanNode {
  /** A task's name; `<task>/check/<check>`, `<task>/repair`, `<task>/publish`; `$start`, `$success`. */
  id: string;
  kind: NodeKind;
  parent?: string;
  /** Absent when it holds none. */
  children?: string[];
  /** The digest of an authored task's definition. */
  digest?: string;
  source?: SourceLocation;
  /** For a check: whether a failure fails its task. */
  required?: boolean;
  import?: ImportRef;
  /** The definition as written, as JSON. */
  definition?: unknown;
  /** The compiled steps it stands for. */
  steps: string[];
}

export interface SourceLocation {
  /** The key path the edit operations take (`tasks.implement`). */
  path: string;
  /** The JSON Pointer of the same place (`/workflow/1`). */
  pointer: string;
  /** 1-based line of the main document. */
  line?: number;
}

export interface ImportRef {
  alias: string;
  path: string;
  /** The imported workflow's name. */
  harness: string;
  plan_digest: string;
}

/** `label`: `passes`, `fails`, `true`, `false`, `body`, `done`, `exhausted`, or absent. */
export interface ExecutionEdge {
  from: string;
  to: string;
  label?: string;
}

/** What reads what: `from` a task id, `$input/<name>` or `$variable/<name>`. */
export interface Binding {
  from: string;
  to: string;
  path: string;
}
