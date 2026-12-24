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

/** Where a message typed beside a loop goes (UI-5). */
export const MESSAGE_DESTINATIONS = Object.freeze(["running_step", "change_loop", "discussion"]);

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
