// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (SL-SPEC-004 VER-1): the shared fixtures of crates/interaction give
// through the WebAssembly build exactly what they give natively, so a
// browser and an editor show what the terminal shows.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { loadModule } from "./fixtures.js";

const loop = await loadModule();
const dir = new URL("../../../crates/interaction/fixtures/", import.meta.url);

const entry = (e) => ({
  conversation: "c1",
  thread: e.thread ?? "main",
  seq: e.seq,
  writer: { kind: "host", id: "h1" },
  at_ms: 1766000000000 + e.seq,
  ...(e.answer ? { answer_id: e.answer } : {}),
  body: e.body,
});

const text = (message) =>
  message.parts
    .filter((p) => p.type === "text")
    .map((p) => p.text)
    .join("\n\n");

for (const name of readdirSync(dir).filter((f) => f.endsWith(".json")).sort()) {
  test(`fixture ${name}`, () => {
    const fixture = JSON.parse(readFileSync(new URL(name, dir), "utf8"));
    const model = new loop.Conversation(fixture.source);
    for (const step of fixture.steps) {
      if (step.entries) model.applyEntries(step.entries.map(entry));
      if (step.frames) model.applyFrames(step.frames);
      if (step.sent) model.sent(step.sent.answer ?? undefined, step.sent.text);
      if (step.connection) model.connection(step.connection);
    }
    const snap = model.snapshot();
    const want = fixture.expect;
    if (want.messages) {
      assert.deepEqual(snap.messages.map((m) => [m.role, text(m), m.state]), want.messages, "messages");
    }
    if (want.media) {
      const types = (list) => list.map((a) => a.media_type ?? null);
      assert.deepEqual(snap.messages.filter((m) => m.media?.length).map((m) => [m.role, types(m.media)]), want.media, "media");
    }
    if (want.calls) {
      const calls = snap.messages.flatMap((m) => m.parts).filter((p) => p.type === "tool");
      assert.deepEqual(
        calls.map((c) => [c.call_id, c.description.action, c.description.title, c.description.intent ?? null, (c.media ?? []).map((a) => a.media_type ?? null)]),
        want.calls,
        "calls",
      );
    }
    if (want.ids) {
      assert.deepEqual(
        snap.messages.filter((m) => m.entry_id).map((m) => [m.role, m.entry, m.entry_id]),
        want.ids,
        "ids",
      );
    }
    if (want.versions) {
      assert.deepEqual(
        snap.messages
          .filter((m) => m.versions?.length)
          .map((m) => [m.role, text(m), m.versions.map((v) => [v.entry, v.cause ?? null, v.chosen])]),
        want.versions,
        "versions",
      );
    }
    if (want.facts) {
      assert.deepEqual(
        snap.messages
          .filter((m) => m.author || m.files?.length || m.mentions?.length || m.mode)
          .map((m) => [m.role, m.author ?? null, m.files ?? [], m.mentions ?? [], m.mode ?? null]),
        want.facts,
        "facts",
      );
    }
    if (want.context) assert.deepEqual(snap.context ? [snap.context.used, snap.context.window ?? null] : null, want.context, "context");
    if (want.timing) {
      const calls = snap.messages.flatMap((m) => m.parts).filter((p) => p.type === "tool");
      assert.deepEqual(calls.map((c) => [c.call_id, c.started_ms ?? null, c.duration_ms ?? null]), want.timing, "timing");
    }
    if (want.usage) {
      assert.deepEqual(
        snap.messages.filter((m) => m.usage).map((m) => [m.role, m.usage.input, m.usage.output, m.usage.cache_read, m.usage.cost_usd ?? null]),
        want.usage,
        "usage",
      );
    }
    if (want.summary) assert.equal(model.summary().text, want.summary, "summary");
    if (want.attention) {
      const ids = model.entities().filter((e) => ["approval", "question", "review", "uncertain"].includes(e.kind));
      assert.deepEqual(ids.map((e) => e.id), want.attention, "attention");
    }
    if (want.stale !== undefined) assert.equal(snap.stale, want.stale, "stale");
    if (want.model) assert.equal(snap.settings.model, want.model, "model");
    if (want.entities) {
      assert.deepEqual(model.entities().map((e) => [e.kind, e.state]), want.entities, "entities");
    }
    if (want.notes) {
      const note = (p) =>
        p.type === "error" ? `error${p.live ? " (in flight)" : ""}: ${p.text}`
        : p.type === "compaction" ? `compaction: ${p.tokens_before} -> ${p.tokens_after}`
        : p.type === "todos" ? `todos: ${p.items.map((i) => `${i.content} (${i.status})`).join(", ")}`
        : p.type === "approval" ? `approval: ${p.tool} ${p.state}${p.by ? ` by ${p.by}` : ""}${p.connector ? ` via ${p.connector.service}/${p.connector.account}/${p.connector.tool}${p.connector.asks ? " (asks)" : ""}` : ""}${p.data_sharing ? ` sharing with ${p.data_sharing.model}${p.data_sharing.allowed ? ` (${p.data_sharing.allowed})` : ""}` : ""}`
        : p.type === "question" ? `question: ${p.id} ${p.state}${p.answer != null ? `: ${p.answer}` : ""}`
        : p.type === "goal" ? `goal: ${p.event} ${p.goal?.objective ?? "-"}`
        : p.type === "delegated" ? `delegated: ${p.to} ${p.task} ${p.status}`
        : p.type === "moved" ? `moved: ${p.from ?? "-"} -> ${p.to} by ${p.initiator}${p.goal_cleared ? " (goal cleared)" : ""}`
        : null;
      assert.deepEqual(snap.messages.flatMap((m) => m.parts).map(note).filter((n) => n !== null), want.notes, "notes");
    }
    if (want.work) {
      assert.deepEqual(model.workTree().map((r) => [r.depth, r.label, r.state]), want.work, "work");
    }
    if (want.threads) {
      assert.deepEqual(
        snap.threads.map((t) => [t.thread, t.what, t.title, t.state, t.tool_calls, t.last_line ?? null]),
        want.threads,
        "threads",
      );
    }
    if (want.changes) {
      assert.deepEqual(model.changedFiles().map((f) => [f.path, f.reviewed]), want.changes, "changes");
    }
    if (want.pane) {
      const pane = model.loopPane(fixture.capabilities);
      assert.ok(pane, "the conversation has a plan but no pane");
      const byRow = (fact) => Object.fromEntries(pane.rows.map((r) => [r.name, fact(r)]));
      const facts = {
        state: pane.header.state,
        caption: pane.header.caption,
        main: [pane.header.main.action, pane.header.main.label, pane.header.main.available],
        rows: pane.rows.map((r) => [r.number, r.name, r.state, r.stale]),
        fields: pane.fields.map((f) => [f.name, f.state, f.state === "filled" ? f.source : f.who]),
        counts: Object.fromEntries(pane.rows.filter((r) => r.counts).map((r) => [r.name, [r.counts.total, r.counts.done, r.counts.running, r.counts.blocked, r.counts.failed]])),
        items: Object.fromEntries(pane.rows.filter((r) => r.items?.length).map((r) => [r.name, r.items.map((i) => [i.id, i.state])])),
        actions: Object.fromEntries(pane.rows.map((r) => [r.name, r.actions.filter((a) => a.available).map((a) => a.action)])),
        header: {
          building: !!pane.header.building,
          loading: !!pane.header.loading,
          revision: pane.revision,
          source: pane.source ?? null,
          differs: !!pane.differs_from_source,
        },
        menu: pane.menu.map((m) => [m.action, m.available]),
        attempts: byRow((r) => (r.attempts ?? []).map((a) => [a.attempt, a.outcome, a.duration_ms ?? null, a.thread ?? null])),
        checks: byRow((r) => (r.checks ?? []).map((c) => [c.name, c.verdict])),
        changed_by: byRow((r) => r.changed_by ?? null),
        changed_in: byRow((r) => r.changed_in ?? null),
        time: byRow((r) => r.duration_ms ?? null),
        prompt: byRow((r) => r.prompt ?? ""),
        done: byRow((r) => r.done ?? ""),
        not_checked: byRow((r) => !!r.not_checked),
      };
      for (const [key, value] of Object.entries(want.pane)) {
        // A map (counts, items, actions) pins only the rows it names.
        if (value !== null && typeof value === "object" && !Array.isArray(value)) {
          for (const [row, rowWant] of Object.entries(value)) assert.deepEqual(facts[key][row], rowWant, `pane ${key} of ${row}`);
        } else {
          assert.deepEqual(facts[key], value, `pane ${key}`);
        }
      }
    } else {
      assert.equal(model.loopPane(fixture.capabilities), null, "a conversation with no plan has no pane");
    }
    for (const a of want.actions ?? []) {
      const got = model.availableActions(a.selection, fixture.capabilities);
      for (const action of a.available ?? []) {
        assert.ok(got.find((x) => x.action === action)?.available, `${action} available in ${JSON.stringify(got)}`);
      }
      for (const [action, reason] of a.unavailable ?? []) {
        const x = got.find((y) => y.action === action);
        assert.ok(x && !x.available && x.reason === reason, `${action} unavailable because ${reason}`);
      }
    }
    if (want.destination) {
      assert.deepEqual(model.resolveDestination(want.destination[0]), want.destination[1], "destination");
    }
    model.free();
  });
}

test("the tool calls a selection stands for are those made while its step ran (SL-SPEC-012 SEL-3)", () => {
  const model = new loop.Conversation("events");
  const call = (id) => ({ event: { ToolCallStarted: { id, name: "edit_file", args: { path: `${id}.rs` } } } });
  const harness = (event) => ({ event: { Harness: { run_id: "r1", event } } });
  model.applyFrames([
    call("before"),
    harness({ event: "started", plan_digest: "p", bundle_digest: null, input_digest: "i" }),
    harness({ event: "step_started", step: "implement", primitive: "agent" }),
    call("c1"),
    call("c2"),
  ]);
  const key = { run: "r1", step: "implement", item: null, attempt: 1 };
  assert.deepEqual(model.callsOf({ kind: "step", key }), ["c1", "c2"]);
  assert.deepEqual(model.callsOf({ kind: "run", run: "r1" }), ["c1", "c2"]);
  assert.deepEqual(model.callsOf({ kind: "tool", call_id: "before" }), ["before"]);
  assert.deepEqual(model.callsOf({ kind: "conversation" }), []);
  model.free();
});
