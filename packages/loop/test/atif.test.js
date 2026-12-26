// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Spec (SL-SPEC-004 D-34, D-35): a page turns a conversation's journal into
// ATIF with sven's own converter: a person's message is a user step, an
// answer with its tool call and result one agent step, and stored content
// the page fetched is put in.

import assert from "node:assert/strict";
import { test } from "node:test";

import { loadModule } from "./fixtures.js";

const loop = await loadModule();

const entry = (seq, body) => ({
  conversation: "c1",
  thread: "main",
  seq,
  writer: { kind: "host", id: "h1" },
  at_ms: 1766000000000 + seq,
  answer_id: "a1",
  body,
});
const inline = (text) => ({ form: "inline", text });

test("a journal becomes the ATIF trajectory sven writes for it", () => {
  const entries = [
    entry(1, { kind: "message", role: "user", content: inline("what is here?") }),
    entry(2, { kind: "tool_call", call_id: "c1", tool: "list_dir", arguments: inline('{"path":"."}') }),
    entry(3, { kind: "tool_result", call_id: "c1", tool: "list_dir", is_error: false, output: inline("README.md") }),
    entry(4, { kind: "message", role: "assistant", content: { form: "stored", digest: "d1", bytes: 9 } }),
  ];
  const t = loop.journalToAtif(entries, { payloads: { d1: "One file." } });
  assert.equal(t.schema_version, "ATIF-v1.7");
  assert.equal(t.session_id, "c1");
  assert.equal(t.agent.name, "sven");
  assert.deepEqual(t.steps.map((s) => s.source), ["user", "agent", "agent"]);
  assert.equal(t.steps[0].message, "what is here?");
  assert.equal(t.steps[1].tool_calls[0].function_name, "list_dir");
  assert.equal(t.steps[2].message, "One file.");

  const unread = loop.journalToAtif(entries);
  assert.equal(unread.steps[2].message, "[9 bytes kept by the record]");
});
