// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The usage record a run's trajectory carries: what the party the run worked
//! for allowed its records to be used for, as the host knew it when the run
//! executed. An application that trains models reads it from
//! `extra.sven.usage_record` and uses a trajectory for training only where it
//! says so; a trajectory without one grants nothing.
//!
//! Swedish Embedded AB implements solutions for agent execution records that
//! carry their own terms of use for its clients. If your team needs expertise
//! in governed learning from agent runs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::run::HarnessRun;

/// What a run's records may be used for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// The records may be used to train models.
    pub training: bool,
    /// The host's reference for the terms that granted it (a version, an
    /// agreement id), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<String>,
}

impl HarnessRun {
    /// Records `usage` in the run's trajectory (`extra.sven.usage_record`).
    /// Without it the trajectory carries no usage record, which grants no
    /// use beyond the run itself.
    #[must_use]
    pub fn with_usage_record(mut self, usage: UsageRecord) -> Self {
        self.usage_record = Some(usage);
        self
    }
}

/// Writes `usage` into `trajectory`'s root `extra.sven`, beside what is there.
pub(super) fn stamp(trajectory: &mut atif::Trajectory, usage: Option<&UsageRecord>) {
    let Some(usage) = usage else {
        return;
    };
    let extra = trajectory.extra.get_or_insert_with(|| json!({}));
    if !extra.is_object() {
        *extra = json!({});
    }
    let sven = extra
        .as_object_mut()
        .expect("an object")
        .entry("sven")
        .or_insert_with(|| json!({}));
    if let Value::Object(sven) = sven {
        sven.insert("usage_record".into(), json!(usage));
    }
}
