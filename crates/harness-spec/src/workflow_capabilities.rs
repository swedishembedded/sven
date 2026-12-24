// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The capabilities a workflow exercises, and the check that a declared
//! grant covers them.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in least-privilege agent
//! programs then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::collections::BTreeSet;

use crate::error::HarnessError;
use crate::gate_steps::split_metric;
use crate::steps::IterateSource;
use crate::workflow::{Check, GateDef, WorkflowSpec};

fn invalid(message: String) -> HarnessError {
    HarnessError::Invalid(message)
}

/// The capabilities the workflow exercises: its agent profile, a shell for
/// every command gate that is used, the verifier for every file or metric
/// check, and reading files for a loop over a file, its covers, and a
/// publication.
pub(super) fn needed(w: &WorkflowSpec) -> BTreeSet<String> {
    let mut needed: BTreeSet<String> = w
        .agent
        .profile
        .capabilities()
        .iter()
        .map(|c| (*c).to_string())
        .collect();
    needed.extend(imported_capabilities(w));
    let mut reads_files = false;
    let mut note = |gate: Option<&GateDef>| match gate {
        Some(GateDef::Command(_)) => {
            needed.insert("ExecuteShell".to_string());
        }
        // A person decides: nothing runs on the machine.
        Some(GateDef::Person(_)) => {}
        _ => {
            needed.insert("RunVerifier".to_string());
        }
    };
    for task in w.all_tasks() {
        if !task.outputs.is_empty() {
            note(None);
        }
        if let Some(check) = task.goal.as_ref().and_then(|g| g.check.as_ref()) {
            note(w.gates.get(check));
        }
        if let Some(command) = &task.command {
            note(Some(&GateDef::Command(command.clone())));
        }
        if let Some(c) = &task.corrections {
            note(w.gates.get(&c.check));
            note(w.gates.get(&c.accept));
        }
        for gate in task
            .for_each
            .iter()
            .filter_map(|e| e.on_item_failure.as_ref())
            .flat_map(|f| &f.verify)
        {
            note(w.gates.get(gate));
        }
        if let Some(until) = &task.until {
            note(split_metric(&until.metric).and_then(|(g, _)| w.gates.get(g)));
            note(None);
        }
        reads_files |= task.for_each.as_ref().is_some_and(|each| {
            matches!(each.source, IterateSource::Json(_)) || !each.covers.is_empty()
        });
        // A publication digests the files it hands over.
        reads_files |= !task.publish.is_empty();
        for check in &task.verify {
            match check {
                Check::Gate(name) | Check::Soft(name) => note(w.gates.get(name)),
                Check::Artifact(_) => note(None),
                Check::Metric(m) => {
                    note(split_metric(&m.metric).and_then(|(g, _)| w.gates.get(g)));
                    note(None);
                }
            }
        }
    }
    for name in &w.success.gates {
        note(w.gates.get(name));
    }
    for reference in w.success.metrics.keys() {
        note(split_metric(reference).and_then(|(g, _)| w.gates.get(g)));
        note(None);
    }
    if reads_files {
        needed.insert("ReadFile".to_string());
    }
    needed
}

pub(super) fn validate(w: &WorkflowSpec) -> Result<(), HarnessError> {
    let Some(declared) = &w.capabilities else {
        return Ok(());
    };
    let declared: BTreeSet<&str> = declared.iter().map(|c| c.as_str()).collect();
    let missing: Vec<String> = needed(w)
        .into_iter()
        .filter(|c| !declared.contains(c.as_str()))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(invalid(format!(
        "capabilities do not cover what the workflow does: missing {} (agent profile `{}` \
         needs {}; command gates need ExecuteShell; file and metric checks need RunVerifier). \
         Add them to `capabilities`, or remove `capabilities` to have them derived.",
        missing.join(", "),
        w.agent.profile.as_str(),
        if w.agent.profile.capabilities().is_empty() {
            "none".to_string()
        } else {
            w.agent.profile.capabilities().join(", ")
        }
    )))
}

/// The capabilities a workflow's imports add to what it needs itself.
fn imported_capabilities(w: &WorkflowSpec) -> BTreeSet<String> {
    let mut needed = BTreeSet::new();
    for task in w.all_tasks() {
        if let Some(offered) = task.use_import.as_deref().and_then(|a| w.resolved.get(a)) {
            needed.insert("SpawnChild".to_string());
            needed.extend(offered.capabilities.iter().cloned());
        }
    }
    needed
}
