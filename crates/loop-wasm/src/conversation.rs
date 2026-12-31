// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements one consistent view of agent work across
// terminals, browsers and editors for its clients. If your team needs
// expertise in shared client logic over WebAssembly then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The interaction model for JavaScript (ADR 0011): a client feeds a
//! [`Conversation`] the journal entries and live frames it receives and draws
//! what it answers, so a browser and an editor show what the terminal shows.
//! Everything crosses the boundary as JSON.

use sven_interaction::actions::{Capabilities, Selection};
use sven_interaction::snapshot::Connection;
use sven_interaction::{Frame, Model, Source};
use wasm_bindgen::prelude::*;

use crate::{parse, text};

/// One conversation's interaction model.
#[wasm_bindgen]
pub struct Conversation(Model);

#[wasm_bindgen]
impl Conversation {
    /// A model of `thread` (the main thread without one) fed from
    /// `source`: `"record"` (entries from the service, frames live only) or
    /// `"events"` (entries derived from the frames).
    ///
    /// # Errors
    ///
    /// `source` is neither.
    #[wasm_bindgen(constructor)]
    pub fn new(source: &str, thread: Option<String>) -> Result<Conversation, JsError> {
        let source = match source {
            "record" => Source::Record,
            "events" => Source::Events,
            other => return Err(JsError::new(&format!("not a source: {other}"))),
        };
        Ok(Self(match thread {
            Some(thread) => Model::new(source, thread),
            None => Model::main(source),
        }))
    }

    /// Applies journal entries (a JSON list), each once by its sequence
    /// number. A body that does not read as its kind (a server's tombstone of
    /// deleted content) is an entry of a kind this release does not know,
    /// which the model skips (JNL-8): it never refuses the whole list.
    ///
    /// # Errors
    ///
    /// `entries` is not a list of journal entries.
    #[wasm_bindgen(js_name = applyEntries)]
    pub fn apply_entries(&mut self, entries: &str) -> Result<(), JsError> {
        let entries = crate::journal_entries(entries)?;
        self.0.apply_entries(&entries);
        Ok(())
    }

    /// Applies live frames (a JSON list).
    ///
    /// # Errors
    ///
    /// `frames` is not a list of frames.
    #[wasm_bindgen(js_name = applyFrames)]
    pub fn apply_frames(&mut self, frames: &str) -> Result<(), JsError> {
        let frames: Vec<Frame> = parse("a list of frames", frames)?;
        self.0.apply_frames(&frames);
        Ok(())
    }

    /// The person sent `text` from this client, for `answer` when the
    /// service named one.
    pub fn sent(&mut self, answer: Option<String>, text: &str) {
        self.0.sent(answer.as_deref(), text);
    }

    /// The client sent a command with `request_id`.
    pub fn submitted(&mut self, request_id: &str, command: &str) {
        self.0.submitted(request_id, command);
    }

    /// The client does not know whether the command arrived.
    pub fn unknown(&mut self, request_id: &str) {
        self.0.unknown(request_id);
    }

    /// The connection changed: `"connected"`, `"reconnecting"` or
    /// `"offline"`.
    ///
    /// # Errors
    ///
    /// `connection` is none of them.
    pub fn connection(&mut self, connection: &str) -> Result<(), JsError> {
        let connection: Connection = parse("a connection", &format!("\"{connection}\""))?;
        self.0.connection(connection);
        Ok(())
    }

    /// The client read the entries again after a loss.
    pub fn refreshed(&mut self) {
        self.0.refreshed();
    }

    /// The snapshot, as JSON.
    #[must_use]
    pub fn snapshot(&self) -> String {
        text(self.0.snapshot())
    }

    /// The one-line summary and the state dimension by dimension, as JSON.
    #[must_use]
    pub fn summary(&self) -> String {
        text(&sven_interaction::summary(self.0.snapshot()))
    }

    /// The entities to show as cards, as JSON.
    #[must_use]
    pub fn entities(&self) -> String {
        text(&sven_interaction::entities(self.0.snapshot()))
    }

    /// The work tree: runs, steps, attempts, gates and agents, as JSON.
    #[must_use]
    #[wasm_bindgen(js_name = workTree)]
    pub fn work_tree(&self) -> String {
        text(&sven_interaction::work_tree(self.0.snapshot()))
    }

    /// The files the conversation changed and which the person reviewed,
    /// as JSON.
    #[must_use]
    #[wasm_bindgen(js_name = changedFiles)]
    pub fn changed_files(&self) -> String {
        text(&sven_interaction::changed_files(self.0.snapshot()))
    }

    /// The loop pane (header, rows, values, menu) as JSON, or `null` when
    /// the conversation holds no plan. `capabilities` is JSON, as for
    /// `availableActions`.
    ///
    /// # Errors
    ///
    /// `capabilities` is not JSON of its kind.
    #[wasm_bindgen(js_name = loopPane)]
    pub fn loop_pane(&self, capabilities: Option<String>) -> Result<String, JsError> {
        let capabilities: Capabilities = match capabilities {
            Some(c) => parse("capabilities", &c)?,
            None => Capabilities::all(),
        };
        Ok(text(&sven_interaction::loop_pane(
            self.0.snapshot(),
            capabilities,
        )))
    }

    /// The conversation's loop as one harness v2 document that sven's
    /// compiler accepts, each filled input written as its value (SAV-6): the
    /// bytes every surface copies.
    ///
    /// # Errors
    ///
    /// Why nothing can be copied: no loop, or a plan that does not compile.
    #[wasm_bindgen(js_name = loopYaml)]
    pub fn loop_yaml(&self) -> Result<String, JsError> {
        sven_interaction::loop_yaml(self.0.snapshot()).map_err(|e| JsError::new(&e))
    }

    /// The client is still reading the conversation's journal (`true`) or has
    /// read it: the loop pane says "Loading the plan" until then.
    pub fn loading(&mut self, loading: bool) {
        self.0.loading(loading);
    }

    /// The person marked `path` reviewed in this client.
    pub fn reviewed(&mut self, path: &str) {
        self.0.reviewed(path);
    }

    /// The actions for `selection` (JSON), with what the host carries out
    /// (`capabilities`, JSON; everything without it), as JSON.
    ///
    /// # Errors
    ///
    /// `selection` or `capabilities` is not JSON of its kind.
    #[wasm_bindgen(js_name = availableActions)]
    pub fn available_actions(
        &self,
        selection: &str,
        capabilities: Option<String>,
    ) -> Result<String, JsError> {
        let selection: Selection = parse("a selection", selection)?;
        let capabilities: Capabilities = match capabilities {
            Some(c) => parse("capabilities", &c)?,
            None => Capabilities::all(),
        };
        Ok(text(&sven_interaction::available_actions(
            self.0.snapshot(),
            &selection,
            capabilities,
        )))
    }

    /// The ids of the tool calls `selection` (JSON) stands for, oldest
    /// first, as JSON (SL-SPEC-012 SEL-3): a call, the calls of a step
    /// execution, or those of every step of a run; none for anything else.
    ///
    /// # Errors
    ///
    /// `selection` is not a selection.
    #[wasm_bindgen(js_name = callsOf)]
    pub fn calls_of(&self, selection: &str) -> Result<String, JsError> {
        let selection: Selection = parse("a selection", selection)?;
        Ok(text(&self.0.snapshot().calls_of(&selection)))
    }

    /// Where the composer's text goes for `selection` (JSON), as JSON.
    ///
    /// # Errors
    ///
    /// `selection` is not a selection.
    #[wasm_bindgen(js_name = resolveDestination)]
    pub fn resolve_destination(&self, selection: &str) -> Result<String, JsError> {
        let selection: Selection = parse("a selection", selection)?;
        Ok(text(&sven_interaction::resolve_destination(
            self.0.snapshot(),
            &selection,
        )))
    }
}
