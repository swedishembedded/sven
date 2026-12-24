// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (UI-3, LOOP-2, EDIT-4): the loop logic a browser or an editor uses is
// sven's own, through WebAssembly: compiling, the plan view, the edit
// operations, the projection of a run, and the live document bound to a
// yjs Y.Doc, whose encoding a plain yjs client can edit directly.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import * as Y from "yjs";

import { DOCUMENT, bundle, entry, loadModule } from "./fixtures.js";

const loop = await loadModule();

test("a bundle compiles, gives its plan view, and edits answer with paths", () => {
  const compiled = loop.compile(bundle());
  assert.equal(compiled.ok, true);
  assert.match(compiled.bundle_digest, /^[0-9a-f]{64}$/);

  const { view } = loop.planView(bundle());
  assert.equal(view.format, "sven-plan-view/1");
  assert.deepEqual(view.nodes.find((n) => n.id === "sweep").children, ["tidy", "lint"]);

  const edited = loop.applyEdits(bundle(), [{ op: "set", path: "tasks.implement.repair.attempts", value: 2 }]);
  assert.equal(edited.ok, true);
  assert.deepEqual(edited.edited.summary.changed, ["implement"]);

  const refused = loop.applyEdits(bundle(), [{ op: "set", path: "tasks.implement.verify", value: ["nope"] }]);
  assert.equal(refused.ok, false);
  assert.equal(refused.errors[0].path, "tasks.implement");

  assert.equal(loop.compile(bundle("name: [")).ok, false);
  assert.throws(() => loop.compile("not a bundle"));
  assert.equal(loop.readPart(DOCUMENT, "gates.test.timeout").value, 30);
});

test("a run's journal shows on the plan view, and revisions compare", () => {
  const { view } = loop.planView(bundle());
  const step = (id) => view.nodes.find((n) => n.id === id).steps[0];
  const state = loop.projectRun(view, [
    entry(1, { kind: "run_started", run: "r1", plan_digest: view.plan_digest, input_digest: "i" }),
    entry(2, { kind: "step_started", run: "r1", step: step("plan"), primitive: "agent" }),
    entry(3, { kind: "attempt_ended", run: "r1", step: step("plan"), outcome: "completed" }),
    entry(4, { kind: "step_started", run: "r1", step: step("tidy"), primitive: "agent", item: "a.rs" }),
  ]);
  assert.equal(state.status, "running");
  assert.equal(state.nodes.plan.status, "passed");
  assert.equal(state.nodes.tidy.status, "running");
  assert.equal(state.nodes.sweep.status, "running");

  const after = loop.planView(bundle(DOCUMENT.replace("Plan the change", "Plan the whole change"))).view;
  const diff = loop.diffRevisions(view, after);
  assert.deepEqual(diff.changed, ["plan"]);
  assert.ok(diff.unchanged.includes("implement"));
});

test("two editors bound to yjs documents converge, whatever edits each makes", () => {
  const ada = new Y.Doc();
  const bob = new Y.Doc();
  const adaLoop = new loop.LoopDocument(ada);
  adaLoop.load(bundle());
  Y.applyUpdate(bob, Y.encodeStateAsUpdate(ada));
  const bobLoop = new loop.LoopDocument(bob);

  // Ada edits through the operations; Bob types into the instruction with
  // plain yjs, as a text editor bound to the document does.
  const applied = adaLoop.applyEdits([
    { op: "set", path: "tasks.plan.task", value: "Plan the change, then list the files and tests." },
    { op: "insert", task: { name: "review", task: "Review it." }, after: "implement" },
  ]);
  assert.equal(applied.ok, true);
  bob.getMap("tasks").get("plan").get("task").insert(0, "First read the issue. ");

  const fromAda = Y.encodeStateAsUpdate(ada, Y.encodeStateVector(bob));
  const fromBob = Y.encodeStateAsUpdate(bob, Y.encodeStateVector(ada));
  Y.applyUpdate(ada, fromBob);
  Y.applyUpdate(bob, fromAda);

  const text = adaLoop.toBundle().bundle.document;
  assert.equal(bobLoop.toBundle().bundle.document, text);
  assert.match(text, /First read the issue\. Plan the change, then list the files and tests\./);
  assert.match(text, /name: review/);
  assert.deepEqual(adaLoop.validate().errors, []);
  const revision = bobLoop.snapshot();
  assert.equal(revision.ok, true);
  assert.equal(bobLoop.planView().view.bundle_digest, revision.revision.digest);

  // A refused edit sends nothing to the shared document.
  let updates = 0;
  ada.on("update", () => updates++);
  assert.equal(adaLoop.applyEdits([{ op: "remove", path: "tasks.nope" }]).ok, false);
  assert.equal(updates, 0);

  // A merge that breaks the loop is shown with its path.
  bob.getMap("document").get("gates").delete("test");
  const errors = bobLoop.validate().errors;
  assert.equal(errors[0].path, "tasks.implement");
  assert.equal(bobLoop.planView().ok, false);

  adaLoop.destroy();
  bobLoop.destroy();
});

test("the plan-view types name every field the schema has", () => {
  const schema = JSON.parse(
    readFileSync(new URL("../../../crates/harness-spec/schema/plan-view.schema.json", import.meta.url), "utf8"),
  );
  const types = readFileSync(new URL("../types/plan-view.d.ts", import.meta.url), "utf8");
  const fields = new Set();
  const walk = (value) => {
    if (Array.isArray(value)) value.forEach(walk);
    else if (value && typeof value === "object") {
      for (const name of Object.keys(value.properties ?? {})) fields.add(name);
      for (const name of value.enum ?? []) if (typeof name === "string") fields.add(name);
      Object.values(value).forEach(walk);
    }
  };
  walk(schema);
  const missing = [...fields].filter((field) => !new RegExp(`\\b${field}\\b`).test(types));
  assert.deepEqual(missing, []);
});
