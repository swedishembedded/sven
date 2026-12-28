// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing and editing one agent
// program the same way in a terminal, a browser and an editor for its
// clients. If your team needs expertise in shared client logic over
// WebAssembly then you can procure our services by sending an email to
// info@swedishembedded.com.
//
// The loop logic of sven, for JavaScript. Every function here is sven's own
// Rust code, compiled to WebAssembly: a client never reads a harness
// document itself. Call `init` once before anything else.

import * as Y from "yjs";

import initWasm, * as wasm from "../wasm/sven_loop_wasm.js";

/**
 * Loads the WebAssembly module. `source` is anything the platform can
 * instantiate: the module's bytes, a `Response`, a URL, a compiled
 * `WebAssembly.Module`. Without one it is fetched from beside this file
 * (`sven_loop_wasm_bg.wasm`, which a bundler must copy along).
 */
export async function init(source) {
  await initWasm({ module_or_path: source ?? new URL("./sven_loop_wasm_bg.wasm", import.meta.url) });
}

/** Loads the WebAssembly module from its bytes, synchronously. */
export function initSync(bytes) {
  wasm.initSync({ module: bytes });
}

const json = (text) => JSON.parse(text);

/** `{sven, loop_document, plan_view}`: the versions this package speaks. */
export const versions = () => json(wasm.versions());

/** Compiles a bundle (`{document, imports?, resources?}`). */
export const compile = (bundle) => json(wasm.compile(JSON.stringify(bundle)));

/** The plan view of a bundle: `{ok: true, view}` or `{ok: false, errors}`. */
export const planView = (bundle) => json(wasm.planView(JSON.stringify(bundle)));

/** Applies edit operations to a bundle's main document. */
export const applyEdits = (bundle, ops, base) =>
  json(wasm.applyEdits(JSON.stringify(bundle), JSON.stringify(ops), base ?? undefined));

/** The value at a key path of a document, or all of it. */
export const readPart = (document, path) => json(wasm.readPart(document, path ?? undefined));

/** A run's journal entries projected onto a plan view. */
export const projectRun = (view, entries, run) =>
  json(wasm.projectRun(JSON.stringify(view), JSON.stringify(entries), run ?? undefined));

/** How revision `after` differs from `before`, task by task. */
export const diffRevisions = (before, after) => json(wasm.diffRevisions(JSON.stringify(before), JSON.stringify(after)));

/**
 * A conversation's journal as an ATIF trajectory, built the way sven builds
 * every trajectory. `payloads` maps the digest of each stored content the
 * page fetched to its text; one it does not name stays a note of its size.
 */
export const journalToAtif = (entries, { thread, payloads } = {}) =>
  json(wasm.journalToAtif(JSON.stringify(entries), thread ?? undefined, payloads ? JSON.stringify(payloads) : undefined));

/**
 * A host's catalog lines (its commands) in the order the terminal shows
 * them for `query`, most recent first by `recent` (entry ids). One ranking
 * for the terminal, the browser and the editor.
 */
export const rankCommands = (lines, query, recent) =>
  json(wasm.rankCommands(JSON.stringify(lines), query ?? "", recent ? JSON.stringify(recent) : undefined));

/** The catalog generation of `candidates` resolved against `facts`. */
export const resolveCatalog = (candidates, facts, number = 0) =>
  json(wasm.resolveCatalog(JSON.stringify(candidates), JSON.stringify(facts), number));

/** The command menu of a generation for `query`. */
export const catalogMenu = (generation, query) => json(wasm.catalogMenu(JSON.stringify(generation), query ?? ""));

/**
 * Whether sven accepts a skill or command file: `{ok: true, name,
 * description, version, sven}` or `{ok: false, error}`.
 */
export const parseSkill = (text) => json(wasm.parseSkill(text));

/** Where a message typed beside a loop goes (UI-5). */
export const MESSAGE_DESTINATIONS = Object.freeze(["running_step", "discussion"]);

/**
 * The live loop document held in a yjs `Y.Doc`. The binding keeps a replica
 * of sven's own mapping in step with the document: every update of the
 * document reaches it, and what it writes (a bundle, edit operations) is
 * applied to the document as one update, so the document's provider sends
 * it to the other editors as usual. Several bindings and plain yjs edits of
 * the same document all merge.
 */
export class LoopDocument {
  #ydoc;
  #replica;
  #listener;
  #origin = Symbol("sven-loop");

  /** Binds `ydoc`. `clientId` names the binding's own replica (random by default). */
  constructor(ydoc, { clientId } = {}) {
    this.#ydoc = ydoc;
    this.#replica = new wasm.LoopDoc(clientId);
    this.#replica.applyUpdate(Y.encodeStateAsUpdate(ydoc));
    this.#listener = (update, origin) => {
      if (origin !== this.#origin) this.#replica.applyUpdate(update);
    };
    ydoc.on("update", this.#listener);
  }

  #write(update) {
    if (update.length > 0) Y.applyUpdate(this.#ydoc, update, this.#origin);
  }

  /** Makes the document hold `bundle`, changing only what differs. */
  load(bundle) {
    this.#write(this.#replica.load(JSON.stringify(bundle)));
  }

  /** Applies edit operations; an edit whose result does not compile changes nothing. */
  applyEdits(ops, base) {
    const answer = json(this.#replica.applyEdits(JSON.stringify(ops), base ?? undefined));
    if (!answer.ok) return answer;
    const { update, ...rest } = answer;
    this.#write(Uint8Array.from(update));
    return rest;
  }

  /** The document as a bundle, with what the merge left unresolved: `{bundle, errors}`. */
  toBundle() {
    return json(this.#replica.toBundle());
  }

  /** The document's text and every problem with its path: `{document, errors}`. */
  validate() {
    return json(this.#replica.validate());
  }

  /** A revision `{bundle, digest, plan_digest}`, refused while the document has problems. */
  snapshot() {
    return json(this.#replica.snapshot());
  }

  /** The plan view of the document as it is, or its problems. */
  planView() {
    const revision = this.snapshot();
    return revision.ok ? planView(revision.revision.bundle) : revision;
  }

  /** Stops following the document and frees the replica. */
  destroy() {
    this.#ydoc.off("update", this.#listener);
    this.#replica.free();
  }
}

/**
 * One conversation's interaction model (ADR 0011): feed it the journal
 * entries and live frames the client receives and draw what it answers, so
 * a browser and an editor show what the terminal shows. `source` is
 * `"record"` (entries from the service; frames show only what is in flight)
 * or `"events"` (entries derived from the frames). Call `free()` when done.
 */
export class Conversation {
  #model;

  constructor(source = "record", thread) {
    this.#model = new wasm.Conversation(source, thread ?? undefined);
  }

  /** Applies journal entries, each once by its sequence number. */
  applyEntries(entries) {
    this.#model.applyEntries(JSON.stringify(entries));
    return this;
  }

  /** Applies live frames (`{answer_id?, part?, offset?, event}`). */
  applyFrames(frames) {
    this.#model.applyFrames(JSON.stringify(frames));
    return this;
  }

  /** The person sent `text` from this client, for `answer` when named. */
  sent(answer, text) {
    this.#model.sent(answer ?? undefined, text);
    return this;
  }

  /** The client sent a command with `requestId`. */
  submitted(requestId, command) {
    this.#model.submitted(requestId, command);
    return this;
  }

  /** The client does not know whether the command arrived (a timeout). */
  unknown(requestId) {
    this.#model.unknown(requestId);
    return this;
  }

  /** `"connected"`, `"reconnecting"` or `"offline"`. */
  connection(state) {
    this.#model.connection(state);
    return this;
  }

  /** The client read the entries again after frames were lost. */
  refreshed() {
    this.#model.refreshed();
    return this;
  }

  snapshot() {
    return json(this.#model.snapshot());
  }

  summary() {
    return json(this.#model.summary());
  }

  entities() {
    return json(this.#model.entities());
  }

  /** The work tree: runs, their steps, attempts and waiting gates, then the agents; each row with its state. */
  workTree() {
    return json(this.#model.workTree());
  }

  /** The files the conversation changed, first changed first, and whether each is reviewed. */
  changedFiles() {
    return json(this.#model.changedFiles());
  }

  /** The loop pane (header, rows, values, menu), or null when the conversation holds no plan. */
  loopPane(capabilities) {
    return json(this.#model.loopPane(capabilities ? JSON.stringify(capabilities) : undefined));
  }

  /**
   * The conversation's loop as one harness v2 document that sven's compiler
   * accepts, each filled input written as its value (SAV-6): the bytes every
   * surface copies. Throws, with the reason, when nothing can be copied.
   */
  loopYaml() {
    return this.#model.loopYaml();
  }

  /** The person marked `path` reviewed in this client. */
  reviewed(path) {
    this.#model.reviewed(path);
    return this;
  }

  /** Every action for `selection`, available or with the reason it is not. */
  availableActions(selection = { kind: "conversation" }, capabilities) {
    return json(
      this.#model.availableActions(JSON.stringify(selection), capabilities ? JSON.stringify(capabilities) : undefined),
    );
  }

  /** The ids of the tool calls `selection` stands for, oldest first: a call, a step execution's, or a run's. */
  callsOf(selection) {
    return json(this.#model.callsOf(JSON.stringify(selection)));
  }

  /** Where the composer's text goes for `selection`. */
  resolveDestination(selection = { kind: "conversation" }) {
    return json(this.#model.resolveDestination(JSON.stringify(selection)));
  }

  free() {
    this.#model.free();
  }
}
