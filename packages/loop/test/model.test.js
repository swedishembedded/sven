// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (UI-3, EDIT-4): the loop logic a browser or an editor uses is
// sven's own, through WebAssembly: compiling, the plan view, the edit
// operations against a revision digest, and the projection of a run.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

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

test("two edits from one revision: one is accepted, the other refused as stale, then applied again", () => {
  // SL-SPEC-002 SYS-03: an edit names the revision digest it was made on.
  const revision = bundle();
  const base = loop.compile(revision).bundle_digest;

  const ada = loop.applyEdits(
    revision,
    [{ op: "set", path: "tasks.plan.task", value: "Plan the change, then list the files and tests." }],
    base,
  );
  assert.equal(ada.ok, true);

  // Bob's edit reaches the loop after Ada's, and names the revision he read.
  const current = { document: ada.edited.document };
  const bob = loop.applyEdits(
    current,
    [{ op: "insert", task: { name: "review", task: "Review it." }, after: "implement" }],
    base,
  );
  assert.equal(bob.ok, false);
  assert.equal(bob.refusal.refused, "stale");
  assert.equal(bob.refusal.current, ada.edited.revision_digest);

  const again = loop.applyEdits(
    current,
    [{ op: "insert", task: { name: "review", task: "Review it." }, after: "implement" }],
    bob.refusal.current,
  );
  assert.equal(again.ok, true);
  assert.match(again.edited.document, /Plan the change, then list the files and tests\./);
  assert.match(again.edited.document, /name: review/);
});

test("the package has no live loop document", () => {
  assert.equal(loop.LoopDocument, undefined);
  assert.equal("loop_document" in loop.versions(), false);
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

test("a template refuses a leftover literal with its step, and carries no value", () => {
  const specific = DOCUMENT.replace("Plan the change, then list the files.", "Plan the change to parser.rs, then list the files.");
  const fills = { target: "parser.rs" };
  const refused = loop.templateOf(bundle(specific), fills);
  assert.equal(refused.ok, false);
  assert.deepEqual(refused.refused, [{ step: "plan", field: "target", literal: "parser.rs" }]);

  const kept = loop.templateOf(bundle(specific), fills, true);
  assert.equal(kept.ok, true);

  const generic = loop.templateOf(bundle(), fills);
  assert.equal(generic.ok, true);
  assert.ok(!generic.document.includes("parser.rs"));
});
