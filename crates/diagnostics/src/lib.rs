// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Diagnostic reports (SL-SPEC-002 section 8): a conversation's journal marks
//! the entries that can show a defect of the system (`diagnostic_flag`,
//! `sven-journal`), and while the conversation is idle a fork of it, run by
//! the conversation's own model, reads a snapshot of the journal around them
//! and keeps one bug report per conversation, beside the journal.
//!
//! - [`Diagnosis`]: one analysis ([`fork`]); it writes only the report, and
//!   its own turns on the [`DIAGNOSTICS_THREAD`].
//! - [`Report`]: the findings by key and the revisions that made them; a
//!   finding seen again updates the earlier one.
//! - [`snapshot`]: what an analysis reads, with secrets stripped.
//! - [`prompt`]: what the model is asked, and how its answer is checked: a
//!   finding cites only entries it was shown.
//! - [`Submission`] and [`Submitter`]: the request a server that takes the
//!   host's `diagnostics` capability takes, and the seam an embedding application
//!   sends it through.
//! - [`DiagnosticsConfig`]: the `diagnostics` configuration section.
//!
//! `docs/guides/diagnostics.md` describes it for a person.

mod config;
pub mod fork;
pub mod prompt;
mod report;
pub mod snapshot;
mod submit;

pub use config::{DiagnosticsConfig, DiagnosticsMode};
pub use fork::{load, report_path, submission_path, Diagnosis, Outcome};
pub use report::{
    Finding, FindingClass, Proposed, Report, Revision, Step, SystemId, Uncertainty, REPORT_VERSION,
};
pub use snapshot::{Snapshot, DIAGNOSTICS_THREAD};
pub use submit::{
    Receipt, ServerState, Submission, SubmitError, Submitter, WireFinding, MAX_FINDINGS,
};
