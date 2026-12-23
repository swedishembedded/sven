// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable streaming between
// agents, models and servers for its clients. If your team needs expertise in
// measuring and tuning streaming protocols then you can procure our services
// by sending an email to info@swedishembedded.com.
//! What reading a server-sent event stream costs, on the shapes sven reads:
//! a command stream of small events, the same stream in tiny fragmented
//! reads, one large event and one image event cut by the network, a model's
//! stream of small lines, and one large line.
//!
//! `cargo bench -p sven-http --bench sse -- [--repeats N] [--out FILE] [FILTER]`
//!
//! Each scenario is timed `repeats` times (each repeat runs it often enough
//! to last at least 20 ms) and prints the median, fastest and slowest time
//! of one pass in microseconds. `--out` writes the same as JSON
//! (`{"scenario": {"median_us", "min_us", "max_us", "bytes"}}`) for a
//! comparison of two builds; no threshold is applied here.

use std::hint::black_box;
use std::time::{Duration, Instant};

use sven_http::sse::{Events, Lines};

/// The bound a command stream reads with.
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;
/// One TCP segment's payload on an ordinary link.
const SEGMENT: usize = 1460;
/// What one read of a buffered body often returns.
const READ: usize = 16 * 1024;

enum Reader {
    Events,
    Lines,
}

struct Scenario {
    name: &'static str,
    reader: Reader,
    stream: Vec<u8>,
    /// The sizes of the reads, repeated in turn until the stream is fed.
    reads: &'static [usize],
    /// What one pass must deliver (events or lines): the decoder is checked
    /// before it is timed.
    delivers: usize,
}

fn command_event(seq: usize) -> String {
    format!(
        "id: {seq}\ndata: {{\"seq\":{seq},\"command\":{{\"kind\":\"user_message\",\"session_id\":\"6f9619ff-8b86-d011-b42d-00c04fc964ff\",\"text\":\"run the tests in the workspace and tell me what fails, then fix the first failure\"}}}}\n\n"
    )
}

fn base64ish(bytes: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    (0..bytes)
        .map(|i| ALPHABET[(i * 7 + i / 3) % 64] as char)
        .collect()
}

fn scenarios() -> Vec<Scenario> {
    let commands: String = (0..2000).map(command_event).collect();
    let keepalives_and_commands: String = (0..2000)
        .map(|n| format!(": keep-alive\n\n{}", command_event(n)))
        .collect();
    let large = format!(
        "data: {{\"output\":\"{}\"}}\n\n",
        base64ish(3 * 1024 * 1024)
    );
    let large_crlf = large.replace('\n', "\r\n");
    let image = format!(
        "event: tool\ndata: {{\"kind\":\"tool_call_finished\",\"images\":[{{\"media_type\":\"image/png\",\"data\":\"{}\"}}]}}\n\n",
        base64ish(1024 * 1024)
    );
    let model_lines: String = (0..20_000)
        .map(|n| format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"token {n} \"}}}}]}}\n\n"))
        .collect();
    let long_line = format!("data: {{\"b\":\"{}\"}}\n", base64ish(2 * 1024 * 1024));
    vec![
        Scenario {
            name: "events/commands/read",
            reader: Reader::Events,
            stream: keepalives_and_commands.clone().into_bytes(),
            reads: &[READ],
            delivers: 2000,
        },
        Scenario {
            name: "events/commands/fragmented",
            reader: Reader::Events,
            stream: commands.into_bytes(),
            reads: &[1, 3, 2, 7, 5, 4, 6],
            delivers: 2000,
        },
        Scenario {
            name: "events/large/read",
            reader: Reader::Events,
            stream: large.into_bytes(),
            reads: &[READ],
            delivers: 1,
        },
        Scenario {
            name: "events/large-crlf/read",
            reader: Reader::Events,
            stream: large_crlf.into_bytes(),
            reads: &[READ],
            delivers: 1,
        },
        Scenario {
            name: "events/image/segment",
            reader: Reader::Events,
            stream: image.into_bytes(),
            reads: &[SEGMENT],
            delivers: 1,
        },
        Scenario {
            name: "lines/model/segment",
            reader: Reader::Lines,
            stream: model_lines.clone().into_bytes(),
            reads: &[SEGMENT],
            delivers: 40_000,
        },
        Scenario {
            name: "lines/model/fragmented",
            reader: Reader::Lines,
            stream: model_lines.into_bytes(),
            reads: &[1, 3, 2, 7, 5, 4, 6],
            delivers: 40_000,
        },
        Scenario {
            name: "lines/long/segment",
            reader: Reader::Lines,
            stream: long_line.into_bytes(),
            reads: &[SEGMENT],
            delivers: 1,
        },
    ]
}

/// Feeds the whole stream once; returns what was delivered.
fn pass(scenario: &Scenario) -> usize {
    let mut delivered = 0;
    let mut events = Events::new(MAX_EVENT_BYTES);
    let mut lines = Lines::new(64 * 1024 * 1024);
    let mut at = 0;
    for &size in scenario.reads.iter().cycle() {
        if at >= scenario.stream.len() {
            break;
        }
        let chunk = &scenario.stream[at..(at + size).min(scenario.stream.len())];
        at += chunk.len();
        delivered += match scenario.reader {
            Reader::Events => {
                black_box(events.push(black_box(chunk)).expect("a valid stream")).len()
            }
            Reader::Lines => black_box(lines.push(black_box(chunk)).expect("a valid stream")).len(),
        };
    }
    delivered
}

fn main() {
    let mut repeats = 9usize;
    let mut out = None;
    let mut filter = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repeats" => {
                repeats = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .expect("--repeats N")
            }
            "--out" => out = args.next(),
            // cargo bench passes --bench to every bench binary.
            "--bench" => {}
            other => filter = Some(other.to_string()),
        }
    }
    let mut results = Vec::new();
    for scenario in scenarios() {
        if filter
            .as_deref()
            .is_some_and(|f| !scenario.name.contains(f))
        {
            continue;
        }
        assert_eq!(pass(&scenario), scenario.delivers, "{}", scenario.name);
        // Enough passes to last 20 ms, found once.
        let started = Instant::now();
        let mut inner = 0u32;
        while started.elapsed() < Duration::from_millis(20) {
            pass(&scenario);
            inner += 1;
        }
        let mut times: Vec<f64> = (0..repeats)
            .map(|_| {
                let started = Instant::now();
                for _ in 0..inner {
                    black_box(pass(&scenario));
                }
                started.elapsed().as_secs_f64() * 1e6 / f64::from(inner)
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        println!(
            "{:<28} median {:>12.1} us  min {:>12.1}  max {:>12.1}  ({} bytes)",
            scenario.name,
            median,
            times[0],
            times[times.len() - 1],
            scenario.stream.len()
        );
        results.push(format!(
            "\"{}\":{{\"median_us\":{median:.3},\"min_us\":{:.3},\"max_us\":{:.3},\"bytes\":{}}}",
            scenario.name,
            times[0],
            times[times.len() - 1],
            scenario.stream.len()
        ));
    }
    if let Some(path) = out {
        std::fs::write(&path, format!("{{{}}}\n", results.join(","))).expect("--out is writable");
    }
}
