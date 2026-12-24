// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements collaborative editing of agent programs for
// its clients. If your team needs expertise in CRDTs for structured
// documents then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The live loop document.
//!
//! A loop is edited by several people and agents at once, each holding a
//! replica of one shared document. This crate maps a harness v2 bundle to
//! that document and back. The merge is `yrs`, the Rust Yjs, with the
//! encoding a JavaScript editor uses through `yjs`
//! (`docs/internals/loop-document.md` is the specification), so a terminal,
//! a browser and an editor extension all edit the same document.
//!
//! * [`LoopDoc::apply_edits`] applies the edit operations of
//!   [`sven_harness_spec::edit`] as document changes and returns them as one
//!   update for the other replicas. An edit whose own result does not
//!   compile changes nothing (EDIT-2).
//! * Replicas exchange updates ([`LoopDoc::diff`], [`LoopDoc::apply_update`])
//!   in any order, any number of times, and reach the same document.
//! * [`LoopDoc::validate`] converts the document back to harness text and
//!   lists every problem with its path: a merge of two edits that each
//!   compiled can still make the document invalid, and the live document
//!   keeps it until a person fixes it (LOOP-3).
//! * [`LoopDoc::snapshot`] takes a revision: the bundle and the digest the
//!   compiler computes, refused while the document has problems.
//!
//! Convergence is not authority: who may change a loop is decided by
//! whoever accepts updates, not by the merge.

mod read;
mod schema;
mod write;

pub use schema::{FORMAT, TEXT_KEYS};

use serde::{Deserialize, Serialize};
use sven_harness_spec::edit::{apply_edits, validate, EditError, EditOp, EditRefusal, Edited};
use sven_harness_spec::HarnessBundle;
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{ArrayRef, Doc, MapRef, OffsetKind, Options, ReadTxn, StateVector, Transact, Update};

/// The document's shared types (see `docs/internals/loop-document.md`).
pub(crate) struct Roots {
    pub document: MapRef,
    pub tasks: MapRef,
    pub workflow: ArrayRef,
    pub imports: MapRef,
    pub resources: MapRef,
    pub meta: MapRef,
}

/// The document converted back to a bundle, with what the merge left that
/// a person must resolve (a task that lost its place).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Materialized {
    pub bundle: HarnessBundle,
    pub errors: Vec<EditError>,
}

/// The main document's text and every problem it has, each with its path:
/// what the merge left and what the compiler refuses. Empty `errors` means
/// the document is a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validation {
    pub document: String,
    pub errors: Vec<EditError>,
}

/// An immutable snapshot of the document: what a run executes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    pub bundle: HarnessBundle,
    /// The bundle digest the compiler computes, which a run pins.
    pub digest: String,
    /// The digest of the compiled main plan.
    pub plan_digest: String,
}

/// An edit that applied: the update to send to the other replicas and the
/// editor's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub update: Vec<u8>,
    pub edited: Edited,
}

/// An update or state vector that is not one this document can apply.
#[derive(Debug, thiserror::Error)]
#[error("not a loop document update: {0}")]
pub struct BadUpdate(String);

/// A bundle the document cannot hold.
#[derive(Debug, thiserror::Error)]
#[error("cannot load the bundle: {0}")]
pub struct LoadError(String);

/// One replica of a loop document.
pub struct LoopDoc {
    doc: Doc,
    roots: Roots,
}

impl Default for LoopDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopDoc {
    /// An empty replica with a random replica id.
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(Options::default())
    }

    /// An empty replica with replica id `client_id`. Two replicas must never
    /// share one.
    #[must_use]
    pub fn with_client_id(client_id: u64) -> Self {
        Self::with_options(Options::with_client_id(client_id))
    }

    fn with_options(options: Options) -> Self {
        // Text offsets count UTF-16 code units, as yjs does in JavaScript.
        let doc = Doc::with_options(Options {
            offset_kind: OffsetKind::Utf16,
            ..options
        });
        let roots = Roots {
            document: doc.get_or_insert_map(schema::DOCUMENT),
            tasks: doc.get_or_insert_map(schema::TASKS),
            workflow: doc.get_or_insert_array(schema::WORKFLOW),
            imports: doc.get_or_insert_map(schema::IMPORTS),
            resources: doc.get_or_insert_map(schema::RESOURCES),
            meta: doc.get_or_insert_map(schema::META),
        };
        Self { doc, roots }
    }

    /// A replica with replica id `client_id` that holds `bundle`. A loop's
    /// document is created once, by one replica; the others start empty and
    /// apply its updates. Two replicas that each load the same bundle hold
    /// two documents, and their merge has every task twice over.
    ///
    /// # Errors
    ///
    /// The bundle's main document cannot be held: see [`LoopDoc::load`].
    pub fn from_bundle(bundle: &HarnessBundle, client_id: u64) -> Result<Self, LoadError> {
        let doc = Self::with_client_id(client_id);
        doc.load(bundle)?;
        Ok(doc)
    }

    /// Makes this replica hold `bundle`, changing only what differs, and
    /// returns that change as an update. This is how a replica takes a
    /// bundle written as text (a file, a person's text editor); it is not
    /// checked by the compiler, since a person may save a draft.
    ///
    /// # Errors
    ///
    /// The main document is not YAML or not a map, a task has no name, two
    /// tasks share one, `workflow` or a `do:` is not a list of tasks, or a
    /// key is not a string. Nothing changes then.
    pub fn load(&self, bundle: &HarnessBundle) -> Result<Vec<u8>, LoadError> {
        let prepared = write::prepare(bundle).map_err(LoadError)?;
        Ok(self.change(|txn, roots| write::write(txn, roots, &prepared)))
    }

    /// Applies `ops` to the document as it is now, validated by the compiler
    /// as one edit ([`sven_harness_spec::edit::apply_edits`]), and returns
    /// the change as an update for the other replicas.
    ///
    /// # Errors
    ///
    /// The refusal of `apply_edits`: a stale `base`, an operation that does
    /// not apply, or a result that does not compile. Nothing changes then.
    pub fn apply_edits(&self, ops: &[EditOp], base: Option<&str>) -> Result<Applied, EditRefusal> {
        let bundle = self.to_bundle().bundle;
        let edited = apply_edits(&bundle, ops, base)?;
        let next = HarnessBundle {
            document: edited.document.clone(),
            ..bundle
        };
        let prepared = write::prepare(&next).map_err(|message| EditRefusal::Invalid {
            errors: vec![EditError {
                op: None,
                path: String::new(),
                message,
            }],
        })?;
        let update = self.change(|txn, roots| write::write(txn, roots, &prepared));
        Ok(Applied { update, edited })
    }

    /// Runs `write` in one transaction and returns what it changed.
    fn change(&self, write: impl FnOnce(&mut yrs::TransactionMut, &Roots)) -> Vec<u8> {
        let before = self.doc.transact().state_vector();
        let mut txn = self.doc.transact_mut();
        write(&mut txn, &self.roots);
        drop(txn);
        self.doc.transact().encode_diff_v1(&before)
    }

    /// The document as a harness bundle, with what the merge left unresolved.
    #[must_use]
    pub fn to_bundle(&self) -> Materialized {
        let txn = self.doc.transact();
        let (document, errors) = read::document(&txn, &self.roots);
        Materialized {
            bundle: HarnessBundle {
                document,
                imports: read::imports(&txn, &self.roots),
                resources: read::resources(&txn, &self.roots),
            },
            errors,
        }
    }

    /// The main document's text and every problem it has, with its path.
    #[must_use]
    pub fn validate(&self) -> Validation {
        let Materialized { bundle, mut errors } = self.to_bundle();
        errors.extend(validate(&bundle));
        Validation {
            document: bundle.document,
            errors,
        }
    }

    /// A revision of the document as it is now.
    ///
    /// # Errors
    ///
    /// Every problem [`LoopDoc::validate`] finds: only a document without
    /// one is a revision.
    pub fn snapshot(&self) -> Result<Revision, Vec<EditError>> {
        let Materialized { bundle, errors } = self.to_bundle();
        if !errors.is_empty() {
            return Err(errors);
        }
        let compiled = bundle.compile().map_err(|_| validate(&bundle))?;
        Ok(Revision {
            digest: compiled.digest,
            plan_digest: compiled.plan.digest,
            bundle,
        })
    }

    /// What this replica has, compactly: send it to another replica to ask
    /// for what it lacks.
    #[must_use]
    pub fn state_vector(&self) -> Vec<u8> {
        self.doc.transact().state_vector().encode_v1()
    }

    /// Everything this replica has that a replica with `state_vector` lacks;
    /// everything for an empty one.
    ///
    /// # Errors
    ///
    /// `state_vector` is not one.
    pub fn diff(&self, state_vector: &[u8]) -> Result<Vec<u8>, BadUpdate> {
        let remote = if state_vector.is_empty() {
            StateVector::default()
        } else {
            StateVector::decode_v1(state_vector).map_err(|e| BadUpdate(e.to_string()))?
        };
        Ok(self.doc.transact().encode_diff_v1(&remote))
    }

    /// Merges an update from another replica. Applying one twice, or in any
    /// order relative to others, changes nothing further.
    ///
    /// # Errors
    ///
    /// `update` is not one.
    pub fn apply_update(&self, update: &[u8]) -> Result<(), BadUpdate> {
        let update = Update::decode_v1(update).map_err(|e| BadUpdate(e.to_string()))?;
        self.doc
            .transact_mut()
            .apply_update(update)
            .map_err(|e| BadUpdate(e.to_string()))
    }
}
