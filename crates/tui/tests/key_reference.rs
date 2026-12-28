// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 KEY-2: the key reference page is the key map, rendered. Run
//! with `--bless` (`make generate/docs/keys`) to rewrite it after the table
//! changed; without it, a page that differs fails.

// An integration test reads and writes files; the drawing task's rule
// (`clippy.toml`) is for the crate's views.
#![allow(clippy::disallowed_methods)]

use std::path::Path;

fn main() {
    let bless = std::env::args().skip(1).any(|arg| arg == "--bless");
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/keys.md");
    let want = sven_tui::key_reference();
    if bless {
        std::fs::write(&page, want).expect("the key reference is written");
        return;
    }
    let got = std::fs::read_to_string(&page).unwrap_or_default();
    if got != want {
        eprintln!("docs/reference/keys.md is not the key map: run `make generate/docs/keys`");
        std::process::exit(1);
    }
    println!("the key reference is the key map");
}
