// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for tracing which versions of
// which files each step of an automated run used and made, for its clients.
// If your team needs expertise in traceable agent inputs and outputs then you
// can procure our services by sending an email to info@swedishembedded.com.
//! What a run's journal says of artifact versions (SL-SPEC-002 ART-5): the
//! versions each step read as inputs, and, for a run whose files a store
//! keeps as versions, no `artifact_published` of the run's own, because the
//! store records the publication (with the version it numbered) and the host
//! takes that entry from the journal path.

use serde_json::Value;
use sven_harness_spec::{ArtifactRef, HarnessPlan, IOType};
use sven_journal::{ArtifactUse, Body, Folded};

/// The artifact versions a run's steps used, and who records publications.
#[derive(Default)]
pub(super) struct ArtifactNotes {
    /// Each step with the versions its templates read, by step id.
    used: Vec<(String, Vec<ArtifactUse>)>,
    /// A store records the run's publications.
    stored_elsewhere: bool,
}

impl ArtifactNotes {
    /// The notes of a run of `plan` whose inputs are `inputs`: a step used
    /// the version of an artifact input when one of its templates reads
    /// `inputs.<name>`.
    pub(super) fn of(plan: &HarnessPlan, inputs: &Value, stored_elsewhere: bool) -> Self {
        let versions: Vec<ArtifactUse> = plan
            .inputs
            .iter()
            .flatten()
            .filter(|(_, input)| input.ty == IOType::Artifact)
            .filter_map(|(name, _)| {
                let artifact = ArtifactRef::from_value(inputs.get(name)?)?;
                Some(ArtifactUse {
                    input: name.clone(),
                    version: artifact.id,
                    digest: artifact.digest,
                })
            })
            .collect();
        let used = plan
            .steps
            .values()
            .filter_map(|step| {
                let text = serde_json::to_string(&step.primitive).ok()?;
                let read: Vec<ArtifactUse> = versions
                    .iter()
                    .filter(|v| reads_input(&text, &v.input))
                    .cloned()
                    .collect();
                (!read.is_empty()).then(|| (step.id.clone(), read))
            })
            .collect();
        Self {
            used,
            stored_elsewhere,
        }
    }

    /// Adds the versions a step used to its step and attempt entries, and
    /// drops the publications a store records.
    pub(super) fn complete(&self, folded: &mut Vec<Folded>) {
        if self.stored_elsewhere {
            folded.retain(|f| !matches!(f.body, Body::ArtifactPublished { .. }));
        }
        for entry in folded.iter_mut() {
            match &mut entry.body {
                Body::StepStarted {
                    step,
                    artifacts_used,
                    ..
                }
                | Body::AttemptEnded {
                    step,
                    artifacts_used,
                    ..
                } => {
                    if let Some((_, read)) = self.used.iter().find(|(id, _)| id == step) {
                        artifacts_used.clone_from(read);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Whether `text` holds the template path `inputs.<name>` as a whole name.
fn reads_input(text: &str, name: &str) -> bool {
    let needle = format!("inputs.{name}");
    text.match_indices(&needle).any(|(at, _)| {
        text[at + needle.len()..]
            .chars()
            .next()
            .is_none_or(|next| !(next.is_alphanumeric() || next == '_' || next == '-'))
    })
}

#[cfg(test)]
mod tests {
    use super::reads_input;

    #[test]
    fn an_input_is_read_by_its_whole_name() {
        assert!(reads_input("{{ inputs.spec }}", "spec"));
        assert!(reads_input("{{ inputs.spec.path }}", "spec"));
        assert!(!reads_input("{{ inputs.spec_two }}", "spec"));
        assert!(!reads_input("{{ outputs.spec }}", "spec"));
    }
}
