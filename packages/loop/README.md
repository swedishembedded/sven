<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements solutions for showing and editing one agent
program the same way in a terminal, a browser and an editor for its clients.
If your team needs expertise in shared client logic and workflow views then
you can procure our services by sending an email to info@swedishembedded.com.
-->

# @swedishembedded/sven-loop

sven's loop logic and loop views for JavaScript. Everything that reads a
harness document is sven's own Rust code compiled to WebAssembly, so a web
page or an editor extension shows exactly what the terminal shows and never
interprets a document itself:

- compile and validate a bundle, with every problem at its key path;
- the plan view (`sven-plan-view/1`) a graph is drawn from;
- the edit operations (`set`, `remove`, `insert`, `move`, `rename`), applied
  against the digest of the revision they were made on;
- a run's journal entries projected onto the plan view's nodes, and the
  difference between two revisions;
- presentational components for React 19 and Preact 11;
- the interaction model a client draws a whole conversation with
  (`Conversation`): journal entries and live frames in, the snapshot, the
  one-line summary, the entities to show as cards, the actions a person can
  take now (with the reason one is not) and where a composed message goes.
- a conversation's journal as an ATIF trajectory (`journalToAtif`), made by
  the converter sven runs natively; stored payloads the page fetched are
  passed by digest, and each one not passed reads as a short placeholder.

## Use

```js
import { init, planView, applyEdits, compile, projectRun } from "@swedishembedded/sven-loop";

await init(); // fetches sven_loop_wasm_bg.wasm from beside the module
// or: await init(bytes | response | url | WebAssembly.Module)

const bundle = { document: yamlText };
const base = compile(bundle).bundle_digest; // the revision the edit is made on
const answer = applyEdits(bundle, [{ op: "set", path: "tasks.implement.repair.attempts", value: 2 }], base);
// answer.ok, answer.edited.{document, revision_digest, summary}, or answer.errors [{path, message}]
// A stale base is refused: answer.refusal = {refused: "stale", current}. Apply the
// same operations again to the revision `current` names.
const view = planView(bundle); // {ok, view}
const state = projectRun(view.view, journalEntries); // node states of the last run
```

There is no shared document: a loop's record is its revisions and the journal.

| Function | Answer |
|---|---|
| `init(source?)`, `initSync(bytes)` | loads the module; call once first |
| `versions()` | `{sven, plan_view}` |
| `compile(bundle)` | `{ok, plan_digest, bundle_digest, task_digests}` or `{ok: false, errors}` |
| `planView(bundle)` | `{ok, view}` or `{ok: false, errors}` |
| `applyEdits(bundle, ops, base?)` | `{ok, edited}` or `{ok: false, errors, refusal?}` |
| `readPart(document, path?)` | `{ok, value}` or the error |
| `projectRun(view, entries, run?)` | `{run, status, reason?, nodes: {id: {status, attempts, items_completed, items_failed, item?, passed?, reason?}}}` |
| `diffRevisions(before, after)` | `{added, removed, changed, unchanged}` task names |

A bundle is `{document, imports?, resources?}` as sven serializes it.

## Components

```js
import { LoopGraph, NodeInspector, StatusBadge, RevisionDiffView, MessageDestination }
  from "@swedishembedded/sven-loop/components";
import "@swedishembedded/sven-loop/styles.css";
```

They are presentational: data in, callbacks out; they fetch nothing and know
nothing of who is signed in. They use only React's element and hook API
(`createElement`, `Fragment`, `useState`), so every component serves both
React and Preact: a Preact application resolves `react` to `preact/compat`
(esbuild: `alias: { react: "preact/compat" }`). No component is React-only.

| Component | Props |
|---|---|
| `LoopGraph` | `view`, `runState?`, `diff?`, `selected?`, `expanded?` (open loops; kept internally without it), `onSelect(id)`, `onToggle(id)`, `labels?` |
| `NodeInspector` | `node`, `state?`, `change?`, `labels?` |
| `StatusBadge` | `status`, `labels?` |
| `RevisionDiffView` | `diff`, `onSelect(id)`, `labels?` |
| `MessageDestination` | `value` (`running_step`, `discussion`), `running`, `onChange(value)`, `name?`, `labels?` |

Every word the components draw is English by default. A host in another
language gives its own words in `labels` (the types name them: `GraphLabels`,
`InspectorLabels`, `DiffLabels`, `StatusLabels`); what it leaves out stays
English.

`layoutPlan(view, {expanded})` is the graph's layout as data, for a client
that draws it itself.

## Visual specification

One picture for every client:

- Tasks run top to bottom in the order a run reaches them, in a column
  `LAYOUT.nodeWidth` wide; a node is `LAYOUT.nodeHeight` high with its id on
  the first line and its kind and run state on the second.
- A `for_each` or `until` loop with a body is one node, marked closed, until
  it is opened (its `+` toggle); open, it is a box around its body tasks.
- A task's checks, repair and publication are dots at its top right, coloured
  by their state.
- Execution edges are solid, on the left of the column; data edges (what a
  task reads from an earlier one) are dashed curves on the right.
- Status colours: pending grey, running blue, passed green, failed red,
  retrying amber, stopped dark grey. A revision's added tasks have a dashed
  green border, changed ones a dashed amber border.
- Every colour is a `--sven-loop-*` custom property in `styles.css`; map them
  onto the host's theme.

## Build

From sven's directory:

```bash
make build/loop     # the wasm module, its glue and dist/
make test/loop      # the tests in Node
make package/loop   # target/loop-pkg/swedishembedded-sven-loop-<version>.tgz
```

The package is built from this checkout only; dependencies are exact
versions with their integrity hashes in `package-lock.json`, installed
without install scripts.

## A conversation

```js
import { init, Conversation } from "@swedishembedded/sven-loop";

await init();
const conversation = new Conversation("record"); // entries come from the service
conversation.applyEntries(entries);             // journal entries, in any order, repeated or not
conversation.applyFrames(frames);               // live frames: {answer_id, part, offset, event}
conversation.summary().text;                    // "Running implement", "Waiting for your approval to run shell"
conversation.entities();                        // cards: [{kind, id, title, summary, state, actions, anchor}]
conversation.availableActions({ kind: "attention", id: "uncertain:r1:send-email" });
conversation.resolveDestination({ kind: "step", key: { run: "r1", step: "implement", attempt: 2 } });
conversation.free();
```

The same fixtures that sven checks natively (`crates/interaction/fixtures`)
run through this build in `test/interaction.test.js`.
