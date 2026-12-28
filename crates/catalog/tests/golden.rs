// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! VER-1 (SL-SPEC-011): the golden answer of `resolve`, `menu` and `admit`
//! for one input (`golden/catalog.json`). The WebAssembly build is checked
//! against the same `expected` (`packages/loop/test/catalog.test.js`), so the
//! terminal, the browser and the editor compute the same catalog.
//!
//! `cargo test -p sven-catalog --test golden -- --bless` writes `expected`
//! from this build; review the change like code. A plain binary, so it takes
//! that argument.

use serde_json::{json, Value};
use sven_catalog::{admit, menu, resolve, Candidate, Facts, Kind, Requester};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/catalog.json");

/// The answer for the fixture's input: per query, each menu line's id, name,
/// bare flag and readiness; per admission, the entry admitted or the refusal.
fn answer(fixture: &Value) -> Value {
    let candidates: Vec<Candidate> = serde_json::from_value(fixture["candidates"].clone()).unwrap();
    let facts: Facts = serde_json::from_value(fixture["facts"].clone()).unwrap();
    let generation = resolve(candidates, &facts, fixture["number"].as_u64().unwrap());
    let menus: serde_json::Map<String, Value> = fixture["queries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|query| {
            let query = query.as_str().unwrap();
            let lines = menu(&generation, query, &[])
                .into_iter()
                .map(|line| json!({"id": line.id, "qualified": line.qualified, "bare": line.bare, "readiness": line.readiness}))
                .collect();
            (query.to_owned(), Value::Array(lines))
        })
        .collect();
    let admissions: Vec<Value> = fixture["admissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|asked| {
            let kind: Kind = serde_json::from_value(asked["kind"].clone()).unwrap();
            let requester: Requester = serde_json::from_value(asked["requester"].clone()).unwrap();
            match admit(
                &generation,
                kind,
                asked["name"].as_str().unwrap(),
                asked["revision"].as_str(),
                None,
                requester,
            ) {
                Ok(entry) => json!({"admitted": entry.id}),
                Err(refusal) => json!({"refused": refusal}),
            }
        })
        .collect();
    json!({"menus": menus, "admissions": admissions})
}

fn main() {
    the_catalog_gives_its_golden_answer(std::env::args().skip(1).any(|arg| arg == "--bless"));
    println!("the catalog gives its golden answer");
}

fn the_catalog_gives_its_golden_answer(bless: bool) {
    let mut fixture: Value =
        serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let computed = answer(&fixture);
    if bless {
        fixture["expected"] = computed;
        std::fs::write(
            FIXTURE,
            serde_json::to_string_pretty(&fixture).unwrap() + "\n",
        )
        .unwrap();
        return;
    }
    assert!(
        !fixture["expected"].is_null(),
        "the fixture has no expected answer: run it with -- --bless and review it"
    );
    assert_eq!(computed, fixture["expected"]);
}
