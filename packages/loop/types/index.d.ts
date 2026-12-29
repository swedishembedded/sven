// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

import type { PlanView } from "./plan-view.js";

export type * from "./plan-view.js";

/** A harness bundle: the main document and what it imports. */
export interface Bundle {
  document: string;
  /** Imported workflows by path relative to the package root. */
  imports?: Record<string, string>;
  /** Skills and scripts: base64 content. */
  resources?: Record<string, { content: string; executable?: boolean }>;
}

/** A problem with its key path (`tasks.implement`; empty for the document). */
export interface LoopError {
  op?: number;
  path: string;
  message: string;
}

export type Refused = { ok: false; errors: LoopError[]; refusal?: { refused: "stale"; current: string } };

export type EditOp =
  | { op: "set"; path: string; value: unknown }
  | { op: "remove"; path: string }
  | { op: "insert"; task: { name: string; [key: string]: unknown }; before?: string; after?: string; into?: string }
  | { op: "move"; task: string; before?: string; after?: string; into?: string }
  | { op: "rename"; task: string; to: string };

export interface Edited {
  document: string;
  plan_digest: string;
  revision_digest: string;
  summary: {
    added: string[];
    removed: string[];
    changed: string[];
    renamed: [string, string][];
    keys_changed: string[];
  };
  /** The summary in one line. */
  text: string;
}

export type NodeStatus = "pending" | "running" | "passed" | "failed" | "retrying" | "stopped";
export type RunStatus = "not_started" | "running" | "completed" | "failed" | "cancelled" | "superseded" | "stopped";

export interface NodeState {
  status: NodeStatus;
  attempts: number;
  items_completed: number;
  items_failed: number;
  item?: string;
  passed?: boolean;
  reason?: string;
}

export interface RunState {
  run: string | null;
  status: RunStatus;
  reason?: string;
  /** By node id; a node that is absent is pending. */
  nodes: Record<string, NodeState>;
}

export interface RevisionDiff {
  added: string[];
  removed: string[];
  changed: string[];
  unchanged: string[];
}

/** A conversation journal entry, as sven writes it. */
export interface JournalEntry {
  conversation: string;
  thread: string;
  seq: number;
  writer: { kind: string; id: string };
  at_ms: number;
  body: { kind: string; [key: string]: unknown };
}

export type MessageDestinationValue = "running_step" | "discussion";

export function init(source?: BufferSource | Response | URL | string | WebAssembly.Module): Promise<void>;
export function initSync(bytes: BufferSource | WebAssembly.Module): void;
export function versions(): { sven: string; plan_view: string };
export function compile(
  bundle: Bundle,
): { ok: true; plan_digest: string; bundle_digest: string; task_digests: Record<string, string> } | Refused;
export function planView(bundle: Bundle): { ok: true; view: PlanView } | Refused;
/** A literal a step still holds although it is the value of a field (SAV-7). */
export interface Leftover {
  step: string;
  field: string;
  literal: string;
}
/**
 * The bundle as a template (SAV-7): no value filled. `refused` lists each
 * leftover literal with its step, for "Make generic"; `keepLiterals` says the
 * person wants them to stay.
 */
export function templateOf(
  bundle: Bundle,
  fills: Record<string, unknown>,
  keepLiterals?: boolean,
): { ok: true; document: string; bundle: Bundle } | { ok: false; refused: Leftover[] } | Refused;
export function applyEdits(bundle: Bundle, ops: EditOp[], base?: string): { ok: true; edited: Edited } | Refused;
export function readPart(document: string, path?: string): { ok: true; value: unknown } | Refused;
export function projectRun(view: PlanView, entries: JournalEntry[], run?: string): RunState;
export function diffRevisions(before: PlanView, after: PlanView): RevisionDiff;
/** A conversation's journal as an ATIF trajectory (ATIF-v1.7), the same sven writes for it. */
export function journalToAtif(
  entries: JournalEntry[],
  options?: { thread?: string; payloads?: Record<string, string> },
): { schema_version: string; session_id?: string; agent: { name: string; version: string }; steps: unknown[] } & Record<string, unknown>;
export const MESSAGE_DESTINATIONS: readonly MessageDestinationValue[];

/** What would make an unavailable command run. */
export type CatalogMove =
  | { kind: "move_to_cloud_environment" }
  | { kind: "continue_on_your_computer" }
  | { kind: "sign_in" }
  | { kind: "connect"; connector: string }
  | { kind: "install"; program: string }
  | { kind: "set_variable"; name: string }
  | { kind: "update_sven" }
  | { kind: "choose_another_model" };
/** Whether a command can run here. */
export type CatalogReadiness =
  | { state: "ready" }
  | { state: "needs_input" }
  | { state: "review" }
  | { state: "unavailable"; reason: string; move?: CatalogMove }
  | { state: "hidden" };
/** One typed argument of a command. */
export interface CatalogArgument {
  name: string;
  kind: "text" | "path" | "attachment" | "choice";
  required: boolean;
  description?: string;
  choices: string[];
}
/** One command of a host's catalog, as its menu lists it. */
export interface CatalogLine {
  id: string;
  qualified: string;
  namespace: string;
  path: string;
  bare: boolean;
  description: string;
  outcome?: string;
  origin: string;
  revision: string;
  arguments: CatalogArgument[];
  relevant: boolean;
  readiness: CatalogReadiness;
  /** For an unavailable command: its reason and the move, as sven words them. */
  hint?: string;
}
/** `lines` in the order the terminal shows them for `query`. */
export function rankCommands(lines: CatalogLine[], query: string, recent?: string[]): CatalogLine[];
/** The catalog generation of `candidates` resolved against `facts`. */
export function resolveCatalog(candidates: unknown[], facts: Record<string, unknown>, number?: number): { number: number; entries: unknown[] };
/** The command menu of a generation for `query`. */
export function catalogMenu(generation: { number: number; entries: unknown[] }, query: string): CatalogLine[];
/** Whether sven accepts a skill or command file. */
export function parseSkill(
  text: string,
): { ok: true; name: string | null; description: string; version: string | null; sven: Record<string, unknown> | null } | { ok: false; error: string };

// The interaction model (ADR 0011).

export type Source = "record" | "events";
export type Connection = "connected" | "reconnecting" | "offline";

export interface Frame {
  answer_id?: string;
  part?: number;
  offset?: number;
  /** When the host saw the event, in milliseconds since the Unix epoch; times the calls only frames show. */
  at_ms?: number;
  event: unknown;
}

export interface StepKey {
  run: string;
  step: string;
  item?: string;
  attempt: number;
}

export type Selection =
  | { kind: "conversation" }
  | { kind: "message"; key: string }
  | { kind: "tool"; call_id: string }
  | { kind: "run"; run: string }
  | { kind: "step"; key: StepKey }
  | { kind: "attention"; id: string };

export interface Capabilities {
  steer: boolean;
  loops: boolean;
  resolve: boolean;
  goals: boolean;
  fork: boolean;
  /** The host holds a loop in the conversation and takes its plan actions. */
  conversation_loops?: boolean;
}

export type Action =
  | "discuss" | "steer" | "change_goal" | "clear_goal" | "mark_goal_met" | "change_plan" | "pause" | "resume"
  | "approve" | "reject" | "block" | "answer" | "resolve_done" | "resolve_redo" | "resolve_skip" | "retry"
  | "start" | "rerun" | "keep_stale" | "stop_step" | "fill" | "close" | "save" | "save_new" | "cancel" | "fork" | "open";

export interface Availability {
  action: Action;
  available: boolean;
  reason?: string;
}

export type Destination =
  | { kind: "discuss" }
  | { kind: "steer"; key: StepKey; label: string }
  | { kind: "change_plan"; run: string }
  | { kind: "invalid"; reason: string; offers: Destination[] };

export interface Summary {
  text: string;
  working: boolean;
  need: "none" | "question" | "approval" | "gate" | "uncertain";
  waiting: number;
  connection: Connection;
  run?: "running" | "paused" | "ended";
  conclusion?: "completed" | "failed" | "cancelled" | "superseded" | "stopped";
}

export interface Entity {
  kind: string;
  id: string;
  title: string;
  summary: string;
  state: string;
  fields?: [string, string][];
  actions?: Action[];
  anchor?: string;
  link?: string;
}

/** One row of the work tree. `selection` is what `availableActions` takes for it. */
export interface WorkRow {
  kind: "run" | "step" | "attempt" | "gate" | "task" | "agent";
  depth: number;
  label: string;
  state: string;
  progress?: string;
  detail?: string[];
  selection?: Selection;
  /** For an agent, its handle: a surface opens the agent's own session by it. */
  agent?: string;
}

/** A file the conversation changed: the calls that changed it, and whether the person reviewed it since. */
export interface ChangedFile {
  path: string;
  calls: string[];
  reviewed: boolean;
}

export type LoopState = "ready" | "running" | "paused" | "blocked" | "completed" | "cancelled";
export type RowState =
  | "pending" | "waiting_for_values" | "running" | "checking" | "repairing" | "blocked" | "completed" | "failed" | "skipped";
export type CheckVerdict = "pending" | "running" | "passed" | "failed";
/** Who changed a plan or a step: "by you" for a person, "by sven" for the model. */
export type ChangedBy = "person" | "model_in_person_turn" | "model_in_loop_turn" | "unknown";

/** One attempt of a step; `thread` is its nested thread when the step has a context of its own. */
export interface AttemptRow {
  attempt: number;
  outcome: "running" | "completed" | "failed" | "retried" | "blocked" | "skipped";
  duration_ms?: number;
  reason?: string;
  verdict?: { status: "done" | "blocked"; text: string; needs?: string };
  thread?: string;
}

export interface PaneRow {
  number: number;
  name: string;
  title: string;
  kind: "message" | "command" | "for_each" | "unknown";
  line: string;
  /** The whole prompt or command (PAN-12). */
  prompt?: string;
  /** The `done` text (PAN-12). */
  done?: string;
  state: RowState;
  attempt: number;
  stale: boolean;
  protected: boolean;
  verdict?: { status: "done" | "blocked"; text: string; needs?: string };
  /** Completed, and nothing checked it: "done, not checked". */
  not_checked?: boolean;
  /** The step's checks, each with its last verdict. */
  checks?: { name: string; verdict: CheckVerdict }[];
  /** Every attempt, oldest first. */
  attempts?: AttemptRow[];
  /** The time the step took, all attempts and checks together. */
  duration_ms?: number;
  /** Who last changed the step, and in which revision; highlight a row whose `changed_in` is the pane's `revision` (PAN-15). */
  changed_by?: ChangedBy;
  changed_in?: number;
  body?: PaneRow[];
  items?: { id: string; state: RowState }[];
  counts?: { total: number; done: number; running: number; blocked: number; failed: number };
  actions: Availability[];
}

export type PaneField = { name: string; description: string; required: boolean; can_change: boolean; frozen_by?: string } & (
  | { state: "filled"; value: string; source: "person" | "model" | "command" | "default" | "unknown"; found_at?: string }
  | { state: "waiting"; who: string }
);

/** The loop pane of a conversation (SL-SPEC-014 section 17): one description every surface draws. */
export interface LoopPane {
  header: {
    name: string;
    state: LoopState;
    steps: number;
    current?: number;
    caption: string;
    main: { action: Action; label: string; available: boolean; reason?: string };
    /** The model is writing the plan in the turn in flight (O-09). */
    building?: boolean;
    /** The journal is still being read (`Conversation.loading`). */
    loading?: boolean;
    /** How long the latest run took, when the record has times. */
    elapsed_ms?: number;
  };
  /** The revision of the plan shown, and who made it. */
  revision: number;
  by?: ChangedBy;
  /** The saved loop the plan was written from or saved as ("Update <name>"). */
  source?: string;
  /** The plan has a source and is not its revision (SAV-1). */
  differs_from_source?: boolean;
  rows: PaneRow[];
  fields: PaneField[];
  menu: Availability[];
}

/** A thread of a separate agent's turns: a loop step with a context of its own, or a subagent (NST-2, NST-5). */
export interface NestedThread {
  thread: string;
  parent: string;
  what: "agent" | "step";
  /** What opened it, as the entry says: the card's title. */
  title: string;
  run?: string;
  step?: string;
  item?: string;
  attempt?: number;
  /** For a subagent, the tool call that started it. */
  call?: string;
  /** Messages the shown thread held when it opened, for a thread opened from it. */
  after_message?: number;
  state: "running" | "done" | "failed";
  tool_calls: number;
  opened_at_ms?: number;
  last_at_ms?: number;
  last_line?: string;
}

/** An image or a sound that came with a message or a tool result. */
export interface Attachment {
  /** The data URL (`form: "inline"`) or where the record keeps it (`form: "stored"`, by digest). */
  content: { form: "inline"; text: string } | { form: "stored"; digest: string; bytes: number } | { form: "artifact"; id: string; version?: string };
  /** Present when the content names it (an inline data URL does). */
  media_type?: string;
}

/** Tokens and cost of an answer's model requests, summed. Absent counters are zero. */
export interface Usage {
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  cost_usd?: number;
}

/** A tool call in words, as every surface shows it. */
export interface ToolDescription {
  action: string;
  title: string;
  category: string;
  intent?: string;
}

/** The `tool` part of a message. */
export interface ToolCallPart {
  type: "tool";
  call_id: string;
  tool: string;
  reply: number;
  arguments: string;
  description?: ToolDescription;
  status: "running" | "succeeded" | "failed";
  /** Milliseconds since the Unix epoch: the call's entry, else its live frame. */
  started_ms?: number;
  /** From the call's entry to its result's, else between its two frames. */
  duration_ms?: number;
  output?: string;
  progress?: string;
  media?: Attachment[];
  entities?: unknown[];
  step?: unknown;
}

/** The `error` part of a message; `live` while only a live frame has shown it. A text that begins `transient: ` is a request asked again. */
export interface ErrorPart {
  type: "error";
  text: string;
  live?: boolean;
}

/** A tool call that waited for approval; decided in place. */
export interface ApprovalPart {
  type: "approval";
  call_id: string;
  tool: string;
  /** Empty when the record shows only the decision. */
  capability: string;
  state: "asked" | "approved" | "refused";
  by?: string;
  /** The call is one of a service the person connected, as the server that keeps the conversation looked it up. */
  connector?: { service: string; account: string; tool: string; asks: boolean };
  /** The call sends the person's data to a model they must allow; `allowed` once they decided to allow it. */
  data_sharing?: { model: string; allowed?: "once" | "always" | "unknown" };
}

/** The conversation moved to another place: a line of the transcript. */
export interface MovedPart {
  type: "moved";
  /** The place it was in; absent when it had none. */
  from?: string;
  to: string;
  initiator: "person" | "agent" | "unknown";
  /** A standing goal was left behind. */
  goal_cleared?: boolean;
  /** When the entry was written, in milliseconds since the Unix epoch, when known. */
  at_ms?: number;
}

/** A question the agent asked the person, and the answer once given. */
export interface QuestionPart {
  type: "question";
  id: string;
  questions: string[];
  link?: string;
  state: "asked" | "answered";
  answer?: string;
}

/** The goal as it stood when it was set, changed, cleared, met or given up. */
export interface GoalPart {
  type: "goal";
  event: "set" | "changed" | "cleared" | "met" | "given_up";
  goal?: { objective: string; status: string; by?: string; met_by_person?: boolean };
  note?: string;
}

/** The snapshot of one conversation; its full shape is sven's `Snapshot`. */
export interface Snapshot {
  /** The conversation the entries applied belong to. */
  conversation?: string;
  /** Every nested thread of the conversation, in the order they were opened; absent when there is none. */
  threads?: NestedThread[];
  thread: string;
  seq: number;
  messages: {
    key: string;
    role: string;
    answer_id?: string;
    /** The first journal entry of the message, and its id (`<conversation>#<seq>`). */
    entry?: number;
    entry_id?: string;
    state: string;
    parts: unknown[];
    attachments?: number;
    media?: Attachment[];
    usage?: Usage;
    /** Where the conversation diverged at this message: each version that started here, oldest first, the latest chosen. Absent when none did. */
    versions?: { entry: number; cause?: "edit" | "regenerate" | "retry" | "unknown"; chosen: boolean }[];
    /** Who wrote a person's words when it is not the conversation's owner: an opaque reference the server resolves for display. */
    author?: string;
    /** The names of the files the person attached, in order. */
    files?: string[];
    /** What the message names or points at, each as a surface shows it. */
    mentions?: string[];
    /** The conversation's mode when an answer began (`plan` is shown as a plan to approve). */
    mode?: string;
  }[];
  /** How full the model's context window was after the last turn that reported it. */
  context?: { used: number; window?: number };
  attention: ({ kind: string } & Record<string, unknown>)[];
  stale: boolean;
  [field: string]: unknown;
}

export class Conversation {
  constructor(source?: Source, thread?: string);
  applyEntries(entries: JournalEntry[]): this;
  applyFrames(frames: Frame[]): this;
  sent(answer: string | undefined, text: string): this;
  submitted(requestId: string, command: string): this;
  unknown(requestId: string): this;
  connection(state: Connection): this;
  refreshed(): this;
  /** The client is still reading the journal; the pane of a conversation known to hold a loop says "Loading the plan". */
  loading(on: boolean): this;
  snapshot(): Snapshot;
  summary(): Summary;
  entities(): Entity[];
  workTree(): WorkRow[];
  /** The loop pane, or null when the conversation holds no plan. */
  loopPane(capabilities?: Capabilities): LoopPane | null;
  /** The loop as one harness v2 document that compiles, filled inputs as values (SAV-6); throws with the reason when nothing can be copied. */
  loopYaml(): string;
  changedFiles(): ChangedFile[];
  reviewed(path: string): this;
  availableActions(selection?: Selection, capabilities?: Capabilities): Availability[];
  resolveDestination(selection?: Selection): Destination;
  /** The ids of the tool calls `selection` stands for, oldest first: a call, a step execution's, or a run's (SL-SPEC-012 SEL-3). */
  callsOf(selection: Selection): string[];
  free(): void;
}
