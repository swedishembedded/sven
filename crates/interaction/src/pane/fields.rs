// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The "Values" line of the pane: each field's state and who fills it.

use sven_vocab::loop_plan::{StepKind, ValueSource};

use super::rows::Ctx;
use super::{FieldState, PaneField};


impl Ctx<'_> {
    pub(super) fn fields(&self) -> Vec<PaneField> {
        self.outline_fields
            .iter()
            .map(|f| {
                let state = match self.snapshot.fills.get(&f.name) {
                    Some(fill) => FieldState::Filled {
                        value: fill.value.clone(),
                        source: fill.source,
                        found_at: fill.found_at.clone(),
                    },
                    None => match &f.default {
                        Some(d) => FieldState::Filled {
                            value: d.clone(),
                            source: ValueSource::Default,
                            found_at: None,
                        },
                        None => FieldState::Waiting {
                            who: self.who_fills(&f.name),
                        },
                    },
                };
                let started = self.outline_steps.iter().any(|s| {
                    // A step that gives the field its value may run: it is the
                    // one that is filling it.
                    s.reads_fields.contains(&f.name)
                        && !s.sets_fields.contains(&f.name)
                        && self.executions(&s.name).next().is_some()
                });
                PaneField {
                    name: f.name.clone(),
                    description: f.description.clone(),
                    required: f.required,
                    state,
                    can_change: !started,
                    frozen_by: self
                        .outline_steps
                        .iter()
                        .find(|s| {
                            s.kind == StepKind::ForEach
                                && s.reads_fields.contains(&f.name)
                                && self.last_run_of(&s.name).is_some()
                        })
                        .map(|s| s.name.clone()),
                }
            })
            .collect()
    }

    /// "sven finds this in step 1", or who gives an input before the start.
    fn who_fills(&self, field: &str) -> String {
        match self
            .outline_steps
            .iter()
            .position(|s| s.sets_fields.iter().any(|f| f == field))
        {
            Some(i) => format!("sven finds this in step {}", i + 1),
            None => "sven finds this when the loop starts".to_string(),
        }
    }
}

