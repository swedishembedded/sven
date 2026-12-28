// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The catalog in the browser and the editor (SL-SPEC-011 T-06, T-07, D-24,
//! D-25): the same ranking of commands the terminal uses, the same
//! resolution a service's cold list needs, and the same parser a skill file
//! is checked with, as sven runs them natively.

use serde_json::json;
use sven_catalog::{Candidate, EntryId, Facts, Generation, MenuLine};
use wasm_bindgen::prelude::*;

use crate::{parse, text};

/// The menu order of `lines` (JSON array of a host's catalog lines) for
/// `query`, most recent first by `recent` (JSON array of entry ids,
/// optional): the order the terminal shows.
///
/// # Errors
///
/// `lines` or `recent` is not JSON of its kind.
#[wasm_bindgen(js_name = rankCommands)]
pub fn rank_commands(lines: &str, query: &str, recent: Option<String>) -> Result<String, JsError> {
    let lines: Vec<MenuLine> = parse("catalog lines", lines)?;
    let recent: Vec<EntryId> = match recent {
        Some(r) => parse("entry ids", &r)?,
        None => Vec::new(),
    };
    Ok(text(&sven_catalog::rank_menu(lines, query, &recent)))
}

/// The generation (JSON) of `candidates` (JSON array) resolved against
/// `facts` (JSON object), numbered `number`.
///
/// # Errors
///
/// `candidates` or `facts` is not JSON of its kind.
#[wasm_bindgen(js_name = resolveCatalog)]
pub fn resolve_catalog(candidates: &str, facts: &str, number: f64) -> Result<String, JsError> {
    let candidates: Vec<Candidate> = parse("catalog candidates", candidates)?;
    let facts: Facts = parse("catalog facts", facts)?;
    // A generation number is a whole number a page of JavaScript can hold.
    let number = if number.is_finite() && number >= 0.0 {
        number.trunc() as u64
    } else {
        0
    };
    Ok(text(&sven_catalog::resolve(candidates, &facts, number)))
}

/// The command menu (JSON lines) of `generation` (JSON) for `query`.
///
/// # Errors
///
/// `generation` is not a generation's JSON.
#[wasm_bindgen(js_name = catalogMenu)]
pub fn catalog_menu(generation: &str, query: &str) -> Result<String, JsError> {
    let generation: Generation = parse("a generation", generation)?;
    Ok(text(&sven_catalog::menu(&generation, query, &[])))
}

/// Whether sven accepts `skill` (a SKILL.md or command file's text):
/// `{ok: true, name, description, version, sven}` or `{ok: false, error}`.
#[wasm_bindgen(js_name = parseSkill)]
#[must_use]
pub fn parse_skill(skill: &str) -> String {
    match sven_workspace::parse_skill_frontmatter(skill) {
        Ok(parsed) => text(&json!({
            "ok": true,
            "name": parsed.name,
            "description": parsed.description,
            "version": parsed.version,
            "sven": parsed.sven_meta,
        })),
        Err(error) => text(&json!({"ok": false, "error": error})),
    }
}
