// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the document-extraction sample's trusted gates decide what its
//! workflow says they decide. The shape gate passes an entry per requested
//! field with page and quote, and refuses a required field left missing; the
//! quote gate reads the document's own text layer with `sven document
//! convert` and refuses a quote that is not on the page it names.
//!
//! Swedish Embedded AB implements solutions for extracting verifiable facts
//! from documents for its clients. If your team needs expertise in
//! evidence-backed document automation then you can procure our services by
//! sending an email to info@swedishembedded.com.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn gate(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("samples/harnesses/document-extraction/gates")
        .join(name)
}

/// Runs a gate in `dir` with this build's `sven` first on `PATH`; true when
/// it passed.
fn passes(dir: &Path, script: &str, args: &[&str]) -> bool {
    let bin = Path::new(env!("CARGO_BIN_EXE_sven")).parent().unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new("python3")
        .arg(gate(script))
        .args(args)
        .current_dir(dir)
        .env("PATH", path)
        .status()
        .expect("python3 runs")
        .success()
}

fn write(dir: &Path, extraction: &Value) {
    std::fs::write(dir.join("extraction.json"), extraction.to_string()).unwrap();
}

#[test]
fn the_gates_pass_quoted_values_and_refuse_a_quote_off_its_page_or_a_required_field_missing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/basic/fixtures/two-page-text.pdf"),
        dir.path().join("doc.pdf"),
    )
    .unwrap();
    let work = dir.path().to_str().unwrap().to_string();
    let fields = json!([
        { "name": "increase", "description": "how much the grant grew", "required": true },
        { "name": "fee", "description": "the borrowing fee" }
    ])
    .to_string();
    let shape = |dir: &Path| passes(dir, "check_extraction.py", &[&fields, "extraction.json"]);
    let quotes = |dir: &Path| {
        passes(
            dir,
            "check_quotes.py",
            &["doc.pdf", "extraction.json", &work],
        )
    };

    write(
        dir.path(),
        &json!([
            { "field": "increase", "value": "3%", "page": 1, "quote": "increased by three  percent" },
            { "field": "fee", "value": 0, "page": 2, "quote": "borrow books without any fee" }
        ]),
    );
    assert!(
        shape(dir.path()) && quotes(dir.path()),
        "a faithful extraction passes"
    );

    write(
        dir.path(),
        &json!([
            { "field": "increase", "value": "3%", "page": 2, "quote": "increased by three percent" },
            { "field": "fee", "missing": true, "reason": "not stated" }
        ]),
    );
    assert!(shape(dir.path()), "an optional field may be missing");
    assert!(
        !quotes(dir.path()),
        "a quote not on the page it names fails"
    );

    write(
        dir.path(),
        &json!([
            { "field": "increase", "missing": true, "reason": "not found" },
            { "field": "fee", "value": 0, "page": 2, "quote": "without any fee" }
        ]),
    );
    assert!(!shape(dir.path()), "a required field may not be missing");
}
