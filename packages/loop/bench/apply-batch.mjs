// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// SL-SPEC-004 PERF-1 for IM-6, through the WebAssembly build: how long
// applying one normal incremental batch (one answer of 8 entries) takes on a
// conversation of 10,000 entries, the same workload as the native
// `crates/interaction/examples/apply_batch.rs`. Writes a
// `sven.interaction/1` result: node bench/apply-batch.mjs <out.json>

import { writeFileSync } from "node:fs";
import { performance } from "node:perf_hooks";

import { loadModule } from "../test/fixtures.js";

const ENTRIES = 10_000;
const BATCHES = 200;
const WARMUP = 20;

const content = (text) => ({ form: "inline", text });

function answer(seq, n) {
  const bodies = [{ kind: "message", role: "user", content: content(`question ${n}: what does the build need?`) }];
  for (let c = 0; c < 3; c++) {
    const call = `c${n}-${c}`;
    bodies.push({ kind: "tool_call", call_id: call, tool: "read_file", arguments: content(`{"path":"src/file${c}.rs"}`) });
    bodies.push({ kind: "tool_result", call_id: call, tool: "read_file", is_error: false, output: content("fn main() {}\n".repeat(20)) });
  }
  bodies.push({ kind: "message", role: "assistant", content: content("The build needs the toolchain and the three sources. ".repeat(6)) });
  return bodies.map((body, i) => ({
    conversation: "c1", thread: "main", seq: seq + i, writer: { kind: "host", id: "h1" },
    at_ms: 1766000000000 + seq + i, answer_id: `a${n}`, body,
  }));
}

const out = process.argv[2];
if (!out) throw new Error("usage: node bench/apply-batch.mjs <out.json>");
const loop = await loadModule();
const model = new loop.Conversation("record");
let seq = 1;
let n = 0;
while (seq <= ENTRIES) {
  const batch = answer(seq, n++);
  seq += batch.length;
  model.applyEntries(batch);
}
const held = model.snapshot().messages.length;
const samples = [];
for (let i = 0; i < WARMUP + BATCHES; i++) {
  const batch = answer(seq, n++);
  seq += batch.length;
  const start = performance.now();
  model.applyEntries(batch);
  const ms = performance.now() - start;
  if (i >= WARMUP) samples.push(ms);
}
const sorted = [...samples].sort((a, b) => a - b);
const p95 = sorted[Math.min(sorted.length, Math.ceil(0.95 * sorted.length)) - 1];
writeFileSync(out, JSON.stringify({
  schema: "sven.interaction/1", runtime: "wasm", entries: ENTRIES, batch_entries: 8, batches: BATCHES, warmup: WARMUP,
  messages_held: held, messages_after: model.snapshot().messages.length, apply_ms: samples, p95_ms: p95, bound_ms: 16,
}, null, 2));
model.free();
