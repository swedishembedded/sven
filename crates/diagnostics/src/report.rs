// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The one diagnostic report of a conversation (DIA-4, DIA-5): its findings,
//! each under a key, and the revisions that made them. A new analysis
//! updates the report; a finding seen again under its key updates the
//! earlier one instead of adding a second.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// The version of the report's format. A reader refuses none: a field it
/// does not know is ignored, a missing one takes its default.
pub const REPORT_VERSION: u32 = 1;

/// The system a report is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemId {
    /// `sven`.
    pub name: String,
    /// The release that ran the conversation and the analysis.
    pub version: String,
}

impl SystemId {
    /// This build of sven.
    #[must_use]
    pub fn this_build() -> Self {
        Self {
            name: "sven".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

/// Whether a finding is a defect of the system or a failure that belongs to
/// the task (DIA-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingClass {
    /// sven, a connector or a protocol did not do what it should have.
    Defect,
    /// The task failed on its own terms: a compile error in the user's code,
    /// a test that fails, a command that exits non-zero.
    TaskFailure,
    /// Something refused as it should be: a permission denied by policy or
    /// by the person.
    Expected,
}

/// How sure an analysis is of a finding (the three levels a server takes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Uncertainty {
    Low,
    Medium,
    /// The default: an analysis that does not say is not sure.
    #[default]
    High,
}

impl Uncertainty {
    /// The level `text` names; anything else is `High`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "medium" => Self::Medium,
            _ => Self::High,
        }
    }
}

/// One step that led to a finding, as the journal shows it. A step names the
/// entry it was seen in, so none is invented (DIA-4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// The entry the step was seen in, `<conversation>#<seq>`.
    pub entry: String,
    /// What happened in it, in a sentence.
    pub what: String,
}

/// One finding of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Names the problem, so the same problem seen again updates this
    /// finding: lowercase letters, digits and `-`.
    pub key: String,
    pub class: FindingClass,
    /// A one-line title, as a bug tracker shows it.
    pub title: String,
    /// The part of the system involved (a tool, a connector, a provider, the
    /// journal).
    pub system: String,
    /// The release of sven the finding was seen in.
    pub version: String,
    /// What happened.
    pub observed: String,
    /// What should have happened.
    pub expected: String,
    /// The steps to reproduce that were seen, in order.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// The journal entries that show it, by id.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// What an inspection would have needed and the journal did not hold.
    #[serde(default)]
    pub missing: Vec<String>,
    /// How sure the analysis is.
    #[serde(default)]
    pub uncertainty: Uncertainty,
    /// The revision that first reported it.
    pub first_revision: u32,
    /// The revision that last saw it.
    pub last_revision: u32,
    /// How many analyses saw it.
    pub occurrences: u32,
}

/// What one analysis changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub revision: u32,
    /// When it was made, milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// The highest journal entry it read.
    pub analyzed_through: u64,
    /// The model that made it (the conversation's own, DIA-8).
    pub model: String,
    /// Keys of the findings it added.
    #[serde(default)]
    pub added: Vec<String>,
    /// Keys of the findings it saw again.
    #[serde(default)]
    pub updated: Vec<String>,
}

/// A conversation's diagnostic report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub version: u32,
    pub conversation: String,
    pub system: SystemId,
    /// The latest revision, 0 before the first analysis.
    pub revision: u32,
    /// The highest journal entry an analysis read: flags up to it are
    /// diagnosed.
    pub analyzed_through: u64,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub revisions: Vec<Revision>,
}

impl Report {
    /// The report of `conversation` before its first analysis.
    #[must_use]
    pub fn new(conversation: &str) -> Self {
        Self {
            version: REPORT_VERSION,
            conversation: conversation.to_string(),
            system: SystemId::this_build(),
            revision: 0,
            analyzed_through: 0,
            findings: Vec::new(),
            revisions: Vec::new(),
        }
    }

    /// The defects among the findings: what a submission carries.
    pub fn defects(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.class == FindingClass::Defect)
    }

    /// Takes in one analysis of the entries up to `analyzed_through`, as the
    /// next revision: a finding whose key the report holds updates it (what
    /// was observed, the steps and what is missing as the analysis now sees
    /// them, its evidence joined), any other is added.
    pub fn revise(&mut self, found: Vec<Proposed>, analyzed_through: u64, model: &str, at_ms: u64) {
        let revision = self.revision + 1;
        let mut added = Vec::new();
        let mut updated = Vec::new();
        for proposed in found {
            match self.findings.iter_mut().find(|f| f.key == proposed.key) {
                Some(earlier) => {
                    let evidence: BTreeSet<String> = earlier
                        .evidence
                        .drain(..)
                        .chain(proposed.evidence)
                        .collect();
                    earlier.evidence = evidence.into_iter().collect();
                    earlier.class = proposed.class;
                    earlier.title = proposed.title;
                    earlier.system = proposed.system;
                    earlier.version = self.system.version.clone();
                    earlier.observed = proposed.observed;
                    earlier.expected = proposed.expected;
                    earlier.steps = proposed.steps;
                    earlier.missing = proposed.missing;
                    earlier.uncertainty = proposed.uncertainty;
                    earlier.last_revision = revision;
                    earlier.occurrences += 1;
                    if !updated.contains(&earlier.key) {
                        updated.push(earlier.key.clone());
                    }
                }
                None => {
                    added.push(proposed.key.clone());
                    self.findings.push(Finding {
                        key: proposed.key,
                        class: proposed.class,
                        title: proposed.title,
                        system: proposed.system,
                        version: self.system.version.clone(),
                        observed: proposed.observed,
                        expected: proposed.expected,
                        steps: proposed.steps,
                        evidence: proposed.evidence,
                        missing: proposed.missing,
                        uncertainty: proposed.uncertainty,
                        first_revision: revision,
                        last_revision: revision,
                        occurrences: 1,
                    });
                }
            }
        }
        self.revision = revision;
        self.analyzed_through = self.analyzed_through.max(analyzed_through);
        self.revisions.push(Revision {
            revision,
            at_ms,
            analyzed_through,
            model: model.to_string(),
            added,
            updated,
        });
    }

    /// Every text field, so a pass can strip secrets from all of them.
    pub(crate) fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        self.findings.iter_mut().flat_map(|f| {
            [
                &mut f.title,
                &mut f.system,
                &mut f.observed,
                &mut f.expected,
            ]
            .into_iter()
            .chain(f.steps.iter_mut().map(|s| &mut s.what))
            .chain(f.missing.iter_mut())
        })
    }
}

/// A finding an analysis proposes, checked against what it read
/// (`crate::prompt::parse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposed {
    pub key: String,
    pub class: FindingClass,
    pub title: String,
    pub system: String,
    pub observed: String,
    pub expected: String,
    pub steps: Vec<Step>,
    pub evidence: Vec<String>,
    pub missing: Vec<String>,
    pub uncertainty: Uncertainty,
}
