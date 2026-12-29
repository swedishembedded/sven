// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 KEY-2: the key reference page is the key map, rendered.
//! `make generate/docs/keys` rewrites it after the table changed.

// An integration test reads and writes files; the drawing task's rule
// (`clippy.toml`) is for the crate's views.
#![allow(clippy::disallowed_methods)]

use std::path::PathBuf;

fn page() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/keys.md")
}

#[test]
fn the_key_reference_is_the_key_map() {
    let written = std::fs::read_to_string(page()).unwrap_or_default();
    assert!(
        written == sven_tui::key_reference(),
        "docs/reference/keys.md is not the key map: run `make generate/docs/keys`"
    );
}

#[test]
#[ignore = "writes the page (make generate/docs/keys)"]
fn write_the_key_reference() {
    std::fs::write(page(), sven_tui::key_reference()).expect("the key reference is written");
}
