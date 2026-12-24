// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for finding where the time of an
// agent run goes without slowing the run down for its clients. If your team
// needs expertise in low-overhead tracing of AI agent systems then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What tracing adds to one model request: the stage a request opens and
//! finishes, with and without a turn open, and the `traceparent` it formats
//! and parses.
//!
//! `cargo bench -p sven-turn --bench trace -- [--repeats N] [FILTER]`
//!
//! Each scenario is timed `repeats` times (each repeat runs it often enough to
//! last at least 20 ms) and prints the median, fastest and slowest time of one
//! pass in nanoseconds; no threshold is applied. A request to a model server
//! takes milliseconds, so these are read against that, not against each other.

use std::hint::black_box;
use std::time::{Duration, Instant};

use sven_turn::trace::{Outcome, Stage, TurnTrace};
use sven_vocab::TraceContext;

/// One timed scenario: its name and one pass.
type Scenario = (&'static str, Box<dyn Fn()>);

fn main() {
    let mut repeats = 9usize;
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
            "--bench" => {}
            other => filter = Some(other.to_string()),
        }
    }

    let untraced = TurnTrace::default();
    let traced = TurnTrace::default();
    let _turn = traced.open_turn(None);
    let header = TraceContext::root().traceparent();

    let scenarios: Vec<Scenario> = vec![
        (
            "request_stage_no_turn",
            Box::new(move || {
                let span = untraced.open(Stage::ModelRequest);
                black_box(span.context());
                span.finish(Outcome::Ok);
            }),
        ),
        (
            "request_stage_in_turn",
            Box::new(move || {
                let span = traced.open(Stage::ModelRequest);
                black_box(span.context().map(TraceContext::traceparent));
                span.finish(Outcome::Ok);
            }),
        ),
        (
            "parse_traceparent",
            Box::new(move || {
                black_box(TraceContext::parse(black_box(&header), None).is_ok());
            }),
        ),
    ];

    for (name, run) in &scenarios {
        if filter.as_deref().is_some_and(|f| !name.contains(f)) {
            continue;
        }
        let started = Instant::now();
        let mut inner = 0u32;
        while started.elapsed() < Duration::from_millis(20) {
            run();
            inner += 1;
        }
        let mut times: Vec<f64> = (0..repeats)
            .map(|_| {
                let started = Instant::now();
                for _ in 0..inner {
                    run();
                }
                started.elapsed().as_secs_f64() * 1e9 / f64::from(inner)
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "{:<24} median {:>10.1} ns  min {:>10.1}  max {:>10.1}",
            name,
            times[times.len() / 2],
            times[0],
            times[times.len() - 1]
        );
    }
}
