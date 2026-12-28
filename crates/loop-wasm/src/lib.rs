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
//! `HarnessBundle` serializes) and updates as bytes. The npm package in
//! `packages/loop` wraps this module with a typed JavaScript API and binds
//! [`LoopDoc`] to a `yjs` document; use the package, not this module.
//!
//! Every answer that can be a refusal is `{"ok": true, ...}` or
//! `{"ok": false, "errors": [{path, message}, ...]}`; malformed input (JSON
//! that is not a bundle, an update that is not one) throws.

use serde::Serialize;
use serde_json::json;
use sven_harness_spec::edit::{self, EditError, EditOp, EditRefusal};
use sven_harness_spec::plan_view::{plan_view, PlanView};
use sven_harness_spec::HarnessBundle;
use sven_journal::Entry;
use wasm_bindgen::prelude::*;

mod atif;
mod catalog;
mod conversation;

pub use atif::journal_to_atif;
pub use catalog::{catalog_menu, parse_skill, rank_commands, resolve_catalog};
pub use conversation::Conversation;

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

/// The package's versions: `{sven, loop_document, plan_view}`.
#[wasm_bindgen]
#[must_use]
pub fn versions() -> String {
    json!({
        "sven": env!("CARGO_PKG_VERSION"),
        "loop_document": sven_loop_doc::FORMAT,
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
    let entries: Vec<Entry> = parse("a list of journal entries", entries)?;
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

/// One replica of a live loop document (`docs/internals/loop-document.md`).
#[wasm_bindgen]
pub struct LoopDoc(sven_loop_doc::LoopDoc);

#[wasm_bindgen]
impl LoopDoc {
    /// An empty replica; `client_id` must be unique among the replicas of
    /// one document (random when left out).
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new(client_id: Option<u32>) -> Self {
        Self(match client_id {
            Some(id) => sven_loop_doc::LoopDoc::with_client_id(u64::from(id)),
            None => sven_loop_doc::LoopDoc::new(),
        })
    }

    /// Makes the replica hold a bundle (changing only what differs) and
    /// returns the change as an update.
    ///
    /// # Errors
    ///
    /// Not a bundle, or one the document cannot hold.
    pub fn load(&self, bundle: &str) -> Result<Vec<u8>, JsError> {
        let bundle: HarnessBundle = parse("a bundle", bundle)?;
        self.0
            .load(&bundle)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// Applies edit operations as document changes: `{ok, edited, update}`
    /// (the update as an array of bytes) or every problem, changing nothing.
    ///
    /// # Errors
    ///
    /// `ops` is not a list of edit operations.
    #[wasm_bindgen(js_name = applyEdits)]
    pub fn apply_edits(&self, ops: &str, base: Option<String>) -> Result<String, JsError> {
        let ops: Vec<EditOp> = parse("a list of edit operations", ops)?;
        Ok(match self.0.apply_edits(&ops, base.as_deref()) {
            Ok(applied) => text(&json!({
                "ok": true,
                "edited": applied.edited,
                "update": applied.update,
            })),
            Err(e) => refusal(e),
        })
    }

    /// Merges an update from another replica.
    ///
    /// # Errors
    ///
    /// `update` is not one.
    #[wasm_bindgen(js_name = applyUpdate)]
    pub fn apply_update(&self, update: &[u8]) -> Result<(), JsError> {
        self.0
            .apply_update(update)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// What this replica has that a replica with `state_vector` lacks.
    ///
    /// # Errors
    ///
    /// `state_vector` is not one.
    pub fn diff(&self, state_vector: &[u8]) -> Result<Vec<u8>, JsError> {
        self.0
            .diff(state_vector)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    /// This replica's state vector.
    #[wasm_bindgen(js_name = stateVector)]
    #[must_use]
    pub fn state_vector(&self) -> Vec<u8> {
        self.0.state_vector()
    }

    /// The document as a bundle: `{bundle, errors}`.
    #[wasm_bindgen(js_name = toBundle)]
    #[must_use]
    pub fn to_bundle(&self) -> String {
        text(&self.0.to_bundle())
    }

    /// The document's text and every problem with its path:
    /// `{document, errors}`.
    #[must_use]
    pub fn validate(&self) -> String {
        text(&self.0.validate())
    }

    /// A revision: `{ok, revision: {bundle, digest, plan_digest}}` or every
    /// problem.
    #[must_use]
    pub fn snapshot(&self) -> String {
        match self.0.snapshot() {
            Ok(revision) => text(&json!({"ok": true, "revision": revision})),
            Err(errors) => refused(errors),
        }
    }
}
