// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing and editing one agent
// program the same way in a terminal, a browser and an editor for its
// clients. If your team needs expertise in WebAssembly and shared client
// logic then you can procure our services by sending an email to
// info@swedishembedded.com.
//! sven's loop logic for JavaScript.
//!
//! A graphical client never interprets a harness document itself: it asks
//! this module, which is the same Rust code the terminal runs. Values cross
//! as JSON text (a bundle is `{document, imports?, resources?}`, as
//! `HarnessBundle` serializes). The npm package in `packages/loop` wraps this
//! module with a typed JavaScript API; use the package, not this module.
//!
//! Every answer that can be a refusal is `{"ok": true, ...}` or
//! `{"ok": false, "errors": [{path, message}, ...]}`; malformed input (JSON
//! that is not a bundle) throws.

use serde::Serialize;
use serde_json::json;
use sven_harness_spec::edit::{self, EditError, EditOp, EditRefusal};
use sven_harness_spec::plan_template;
use sven_harness_spec::plan_view::{plan_view, PlanView};
use sven_harness_spec::HarnessBundle;
use sven_journal::{Entry, RawEntry};
use wasm_bindgen::prelude::*;

mod atif;
mod catalog;
mod conversation;

pub use atif::journal_to_atif;
pub use catalog::{catalog_menu, parse_skill, rank_commands, resolve_catalog};
pub use conversation::Conversation;

/// Journal entries from a JSON list, each body as this release reads it: a
/// body that does not read as its kind (a server's tombstone of deleted
/// content) is an entry of a kind it does not know, skipped by every view
/// (JNL-8), so one such entry never refuses the whole list.
pub(crate) fn journal_entries(entries: &str) -> Result<Vec<Entry>, JsError> {
    let raw: Vec<RawEntry> = parse("a list of journal entries", entries)?;
    Ok(raw.iter().map(RawEntry::typed).collect())
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(what: &str, text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(|e| JsError::new(&format!("not {what}: {e}")))
}

pub(crate) fn text(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|e| {
        json!({"ok": false, "errors": [{"path": "", "message": e.to_string()}]}).to_string()
    })
}

fn refused(errors: Vec<EditError>) -> String {
    text(&json!({"ok": false, "errors": errors}))
}

fn refusal(refusal: EditRefusal) -> String {
    match refusal {
        EditRefusal::Invalid { errors } => refused(errors),
        stale @ EditRefusal::Stale { .. } => {
            text(&json!({"ok": false, "errors": [], "refusal": stale}))
        }
    }
}

/// The package's versions: `{sven, plan_view}`.
#[wasm_bindgen]
#[must_use]
pub fn versions() -> String {
    json!({
        "sven": env!("CARGO_PKG_VERSION"),
        "plan_view": sven_harness_spec::plan_view::PLAN_VIEW_FORMAT,
    })
    .to_string()
}

/// Compiles a bundle: `{ok, plan_digest, bundle_digest, task_digests}` or
/// its problems.
///
/// # Errors
///
/// `bundle` is not a bundle's JSON.
#[wasm_bindgen]
pub fn compile(bundle: &str) -> Result<String, JsError> {
    let bundle: HarnessBundle = parse("a bundle", bundle)?;
    Ok(match bundle.compile() {
        Ok(compiled) => text(&json!({
            "ok": true,
            "plan_digest": compiled.plan.digest,
            "bundle_digest": compiled.digest,
            "task_digests": compiled.plan.task_digests,
        })),
        Err(_) => refused(edit::validate(&bundle)),
    })
}

/// The plan view of a bundle: `{ok, view}` or its problems.
///
/// # Errors
///
/// `bundle` is not a bundle's JSON.
#[wasm_bindgen(js_name = planView)]
pub fn plan_view_of(bundle: &str) -> Result<String, JsError> {
    let bundle: HarnessBundle = parse("a bundle", bundle)?;
    Ok(match plan_view(&bundle) {
        Ok(view) => text(&json!({"ok": true, "view": view})),
        Err(_) => refused(edit::validate(&bundle)),
    })
}

/// Applies edit operations to a bundle's main document: `{ok, edited}` or
/// every problem (`refusal` names a stale base).
///
/// # Errors
///
/// `bundle` or `ops` is not JSON of its kind.
#[wasm_bindgen(js_name = applyEdits)]
pub fn apply_edits(bundle: &str, ops: &str, base: Option<String>) -> Result<String, JsError> {
    let bundle: HarnessBundle = parse("a bundle", bundle)?;
    let ops: Vec<EditOp> = parse("a list of edit operations", ops)?;
    Ok(match edit::apply_edits(&bundle, &ops, base.as_deref()) {
        Ok(edited) => text(&json!({"ok": true, "edited": edited})),
        Err(e) => refusal(e),
    })
}

/// A bundle as a template (SAV-7): `fills` is the JSON object of the values
/// the plan's fields hold, `keep_literals` says the person wants a leftover
/// literal to stay. Answers `{ok: true, document, bundle}`, the bundle with no
/// value filled; `{ok: false, refused: [{step, field, literal}]}` while a step
/// still holds a literal that equals a filled value (the person is offered
/// "Make generic"); or `{ok: false, errors: [{path, message}]}` for any other
/// problem. The same check a service runs before it saves a template.
///
/// # Errors
///
/// `bundle` or `fills` is not JSON of its kind.
#[wasm_bindgen(js_name = templateOf)]
pub fn template_of(
    bundle: &str,
    fills: &str,
    keep_literals: Option<bool>,
) -> Result<String, JsError> {
    let bundle: HarnessBundle = parse("a bundle", bundle)?;
    let fills: std::collections::BTreeMap<String, serde_json::Value> =
        parse("a map of field values", fills)?;
    let keep = keep_literals.unwrap_or(false);
    let problems = |problems: Vec<sven_harness_spec::plan_author::Problem>| {
        refused(
            problems
                .into_iter()
                .map(|p| EditError {
                    op: None,
                    path: p.argument,
                    message: p.message,
                })
                .collect(),
        )
    };
    if !keep {
        match plan_template::leftover_literals(&bundle, &fills) {
            Ok(found) if !found.is_empty() => {
                return Ok(text(&json!({"ok": false, "refused": found})));
            }
            Ok(_) => {}
            Err(p) => return Ok(problems(vec![p])),
        }
    }
    Ok(match plan_template::template_of(&bundle, &fills, true) {
        Ok(template) => {
            text(&json!({"ok": true, "document": template.document, "bundle": template}))
        }
        Err(found) => problems(found),
    })
}

/// The value at a key path of a document (all of it without one):
/// `{ok, value}` or the problem.
#[wasm_bindgen(js_name = readPart)]
#[must_use]
pub fn read_part(document: &str, path: Option<String>) -> String {
    match edit::read_part(document, path.as_deref()) {
        Ok(value) => text(&json!({"ok": true, "value": value})),
        Err(e) => refused(vec![e]),
    }
}

/// A run's journal entries projected onto a plan view (the last run the
/// entries start, without `run`).
///
/// # Errors
///
/// `view` is not a plan view or `entries` not a list of journal entries.
#[wasm_bindgen(js_name = projectRun)]
pub fn project_run(view: &str, entries: &str, run: Option<String>) -> Result<String, JsError> {
    let view: PlanView = parse("a plan view", view)?;
    let entries = journal_entries(entries)?;
    Ok(text(&sven_plan_model::project_run(
        &view,
        &entries,
        run.as_deref(),
    )))
}

/// How the revision `after` differs from `before`, task by task.
///
/// # Errors
///
/// Either is not a plan view.
#[wasm_bindgen(js_name = diffRevisions)]
pub fn diff_revisions(before: &str, after: &str) -> Result<String, JsError> {
    let before: PlanView = parse("a plan view", before)?;
    let after: PlanView = parse("a plan view", after)?;
    Ok(text(&sven_plan_model::diff_revisions(&before, &after)))
}
