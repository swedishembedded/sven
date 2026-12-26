// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A conversation's journal as an ATIF trajectory in the browser
//! (SL-SPEC-004 D-34, D-35): the same converter sven runs natively, so the
//! ATIF a person or an admin copies from a page is the ATIF sven writes for
//! the same journal.

use std::collections::HashMap;

use sven_journal::{Content, Entry, MAIN_THREAD};
use wasm_bindgen::prelude::*;

use crate::{parse, text};

/// The ATIF trajectory (JSON) of `thread` (the main thread when absent) of
/// the journal `entries` (JSON array). `payloads` (JSON object, optional)
/// maps the digest of each stored content the page fetched to its text; a
/// stored content it does not name stays a note of its size.
///
/// # Errors
///
/// `entries` or `payloads` is not JSON of its kind.
#[wasm_bindgen(js_name = journalToAtif)]
pub fn journal_to_atif(
    entries: &str,
    thread: Option<String>,
    payloads: Option<String>,
) -> Result<String, JsError> {
    let entries: Vec<Entry> = parse("journal entries", entries)?;
    let payloads: HashMap<String, String> = match payloads {
        Some(p) => parse("payloads by digest", &p)?,
        None => HashMap::new(),
    };
    let read = |content: &Content| match content {
        Content::Stored { digest, .. } => payloads.get(digest).cloned(),
        _ => None,
    };
    let thread = thread.unwrap_or_else(|| MAIN_THREAD.to_string());
    Ok(text(&sven_trajectory::journal::trajectory(
        &entries, &thread, &read,
    )))
}
