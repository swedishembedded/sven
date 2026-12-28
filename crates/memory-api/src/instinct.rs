// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that learn narrow habits only from
// verified evidence, for its clients. If your team needs expertise in
// agents that improve under their operator's control then you can procure
// our services by sending an email to info@swedishembedded.com.
//! An instinct (SL-SPEC-011 section 18): a narrow learned habit with a
//! trigger, a recommendation, an exception, a scope, its sources and
//! counterexamples, an owner and an expiry. It is a memory unit like any
//! note: it starts as a candidate, and the host makes it active only on
//! verified evidence that it helped (LRN-2). It is text an agent reads; it
//! never grants a tool, a scope, a mode or a destination (LRN-3).

use std::collections::BTreeSet;

use crate::{IngestRequest, NewUnit, Provenance, SourceId, SpaceId, UnitKind};

/// The tag every instinct carries, so a host lists them apart.
pub const INSTINCT_TAG: &str = "kind:instinct";

/// The longest text of one field.
pub const MAX_FIELD_CHARS: usize = 2000;

/// A proposed habit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instinct {
    /// When it applies, in words ("a size increase in a multi-image release").
    pub trigger: String,
    /// What to do then.
    pub recommendation: String,
    /// When it does not apply.
    pub exception: String,
    /// Where it holds: a repository, a project, a task class.
    pub scope: String,
    /// What it was learned from: run, conversation or record ids.
    pub sources: Vec<String>,
    /// Cases where it did not help.
    pub counterexamples: Vec<String>,
    /// Who answers for it.
    pub owner: String,
    /// When it is looked at again (`YYYY-MM-DD`), if it is.
    pub expires: Option<String>,
}

impl Instinct {
    /// Why the instinct is refused: an empty trigger, recommendation, scope
    /// or owner, or a field longer than [`MAX_FIELD_CHARS`].
    ///
    /// # Errors
    ///
    /// The reason.
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("trigger", &self.trigger),
            ("recommendation", &self.recommendation),
            ("scope", &self.scope),
            ("owner", &self.owner),
        ] {
            if value.trim().is_empty() {
                return Err(format!("an instinct needs a {name}"));
            }
        }
        let fields = [
            &self.trigger,
            &self.recommendation,
            &self.exception,
            &self.scope,
            &self.owner,
        ];
        if fields.iter().any(|f| f.chars().count() > MAX_FIELD_CHARS)
            || self
                .sources
                .iter()
                .chain(&self.counterexamples)
                .any(|f| f.chars().count() > MAX_FIELD_CHARS)
        {
            return Err(format!(
                "a field is longer than {MAX_FIELD_CHARS} characters"
            ));
        }
        Ok(())
    }

    /// The instinct's text, one field a line, the form [`Self::parse`] reads.
    #[must_use]
    pub fn text(&self) -> String {
        let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut lines = vec![
            format!("When: {}", one_line(&self.trigger)),
            format!("Do: {}", one_line(&self.recommendation)),
            format!("Except: {}", one_line(&self.exception)),
            format!("Scope: {}", one_line(&self.scope)),
            format!("Owner: {}", one_line(&self.owner)),
        ];
        lines.extend(
            self.sources
                .iter()
                .map(|s| format!("Source: {}", one_line(s))),
        );
        lines.extend(
            self.counterexamples
                .iter()
                .map(|c| format!("Counterexample: {}", one_line(c))),
        );
        if let Some(expires) = &self.expires {
            lines.push(format!("Expires: {}", one_line(expires)));
        }
        lines.join("\n")
    }

    /// The instinct `text` holds, or `None` when it is not one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut instinct = Self {
            trigger: String::new(),
            recommendation: String::new(),
            exception: String::new(),
            scope: String::new(),
            sources: Vec::new(),
            counterexamples: Vec::new(),
            owner: String::new(),
            expires: None,
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            let value = value.trim().to_string();
            match key {
                "When" => instinct.trigger = value,
                "Do" => instinct.recommendation = value,
                "Except" => instinct.exception = value,
                "Scope" => instinct.scope = value,
                "Owner" => instinct.owner = value,
                "Source" => instinct.sources.push(value),
                "Counterexample" => instinct.counterexamples.push(value),
                "Expires" => instinct.expires = Some(value),
                _ => {}
            }
        }
        instinct.validate().ok().map(|()| instinct)
    }

    /// The request that records the instinct in `space` as `source_id`, a
    /// candidate unit with the [`INSTINCT_TAG`].
    #[must_use]
    pub fn into_request(
        self,
        space: SpaceId,
        source_id: SourceId,
        provenance: Provenance,
    ) -> IngestRequest {
        let text = self.text();
        let tags: BTreeSet<String> =
            [INSTINCT_TAG.to_string(), format!("scope:{}", self.scope)].into();
        IngestRequest {
            space,
            source_id,
            label: crate::label_of(&format!("Instinct: {}", self.trigger)),
            text: text.clone(),
            tags,
            provenance,
            units: vec![NewUnit::whole(UnitKind::Prose, &text)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instinct() -> Instinct {
        Instinct {
            trigger: "a size increase in this repository's multi-image release".into(),
            recommendation: "check each build domain before attributing the increase".into(),
            exception: "a single-image build".into(),
            scope: "repository rune".into(),
            sources: vec!["run 42".into()],
            counterexamples: vec!["run 51: the bootloader alone grew".into()],
            owner: "person:alice".into(),
            expires: Some("2027-06-30".into()),
        }
    }

    #[test]
    fn an_instinct_reads_back_from_its_text_and_needs_its_essentials() {
        let original = instinct();
        assert_eq!(Instinct::parse(&original.text()), Some(original.clone()));
        let mut empty = original;
        empty.owner = " ".into();
        assert!(empty.validate().is_err());
        assert_eq!(Instinct::parse("just a note"), None);
    }
}
