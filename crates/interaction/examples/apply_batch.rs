// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent interfaces that stay fast on long
// conversations for its clients. If your team needs expertise in measuring
// event-sourced views then you can procure our services by sending an email
// to info@swedishembedded.com.
//! SL-SPEC-004 PERF-1 for IM-6, natively: how long applying one normal
//! incremental batch (one answer: the person's message, three tool calls
//! with their results, the answer) takes on a conversation of 10,000
//! entries. Writes a `sven.interaction/1` result:
//!
//! ```text
//! cargo run --release -p sven-interaction --example apply_batch -- <out.json>
//! ```

use std::time::Instant;

use serde_json::{json, Value};
use sven_interaction::{Model, Source};
use sven_journal::Entry;

/// Entries in the conversation the batches are applied to.
const ENTRIES: usize = 10_000;
/// Batches measured, after the warm-up ones.
const BATCHES: usize = 200;
const WARMUP: usize = 20;

fn content(text: &str) -> Value {
    json!({"form": "inline", "text": text})
}

/// One answer's entries from `seq`: 8 of them.
fn answer(seq: u64, n: u64) -> Vec<Entry> {
    let id = format!("a{n}");
    let mut bodies = vec![json!({"kind": "message", "role": "user",
        "content": content(&format!("question {n}: what does the build need?"))})];
    for c in 0..3 {
        let call = format!("c{n}-{c}");
        bodies.push(
            json!({"kind": "tool_call", "call_id": call, "tool": "read_file",
            "arguments": content(&format!("{{\"path\":\"src/file{c}.rs\"}}"))}),
        );
        bodies.push(
            json!({"kind": "tool_result", "call_id": call, "tool": "read_file",
            "is_error": false, "output": content(&"fn main() {}\n".repeat(20))}),
        );
    }
    bodies.push(json!({"kind": "message", "role": "assistant",
        "content": content(&"The build needs the toolchain and the three sources. ".repeat(6))}));
    bodies
        .into_iter()
        .enumerate()
        .map(|(i, body)| {
            let at = seq + i as u64;
            serde_json::from_value(json!({
                "conversation": "c1", "thread": "main", "seq": at,
                "writer": {"kind": "host", "id": "h1"}, "at_ms": 1_766_000_000_000_u64 + at,
                "answer_id": id, "body": body,
            }))
            .expect("a journal entry")
        })
        .collect()
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .expect("usage: apply_batch <out.json>");
    let mut model = Model::main(Source::Record);
    let mut seq = 1;
    let mut n = 0;
    while (seq as usize) <= ENTRIES {
        let batch = answer(seq, n);
        seq += batch.len() as u64;
        n += 1;
        model.apply_entries(&batch);
    }
    let held = model.snapshot().messages.len();
    let mut samples = Vec::with_capacity(BATCHES);
    for i in 0..WARMUP + BATCHES {
        let batch = answer(seq, n);
        seq += batch.len() as u64;
        n += 1;
        let start = Instant::now();
        model.apply_entries(&batch);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        if i >= WARMUP {
            samples.push(ms);
        }
    }
    let mut sorted = samples.clone();
    sorted.sort_by(f64::total_cmp);
    let result = json!({
        "schema": "sven.interaction/1",
        "runtime": "native",
        "entries": ENTRIES,
        "batch_entries": 8,
        "batches": BATCHES,
        "warmup": WARMUP,
        "messages_held": held,
        "messages_after": model.snapshot().messages.len(),
        "apply_ms": samples,
        "p95_ms": percentile(&sorted, 0.95),
        "bound_ms": 16.0,
    });
    std::fs::write(&out, serde_json::to_string_pretty(&result).expect("json"))
        .expect("the result file");
}
