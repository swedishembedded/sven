// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for handing a proven agent process
// on as one document anyone can run, for its clients. If your team needs
// expertise in portable agent workflows then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The loop as one document (SL-SPEC-014 SAV-6): what every surface copies,
//! computed here so that they copy the same bytes. It is a function of the
//! record: the plan's revision as the journal holds it and the values the
//! fields got.

use std::collections::BTreeMap;

use serde_json::Value;
use sven_harness_spec::plan_author::describe;
use sven_harness_spec::plan_template::loop_yaml as document_of;
use sven_harness_spec::HarnessBundle;

use crate::snapshot::Snapshot;

/// The values the fields of the plan hold, read from the record. A value the
/// record keeps elsewhere is included as the record shows it (a placeholder
/// that names its size), so that its field is never missing from the answer;
/// [`template_fills`] is what a check against the values uses.
#[must_use]
pub fn fill_values(snapshot: &Snapshot) -> BTreeMap<String, Value> {
    snapshot
        .fills
        .iter()
        .map(|(name, fill)| {
            let value = serde_json::from_str(&fill.value)
                .unwrap_or_else(|_| Value::String(fill.value.clone()));
            (name.clone(), value)
        })
        .collect()
}

/// The values a template is checked against (SAV-7): every field's value.
///
/// # Errors
///
/// A value is kept elsewhere in the record, so it cannot be compared with the
/// plan's text: a check that skipped it would pass what it must refuse, so
/// the template is not saved.
pub fn template_fills(snapshot: &Snapshot) -> Result<BTreeMap<String, Value>, String> {
    if let Some((name, _)) = snapshot.fills.iter().find(|(_, f)| f.kept) {
        return Err(format!(
            "the value of `{name}` is kept elsewhere in the record, so the template cannot be checked against it and is not saved"
        ));
    }
    Ok(fill_values(snapshot))
}

/// The plan's document of the conversation's loop: its current revision,
/// every filled input written as that input's value, an unfilled field kept
/// as a declared input. It compiles with sven's own compiler, or nothing is
/// returned and the reason is (SAV-6).
///
/// # Errors
///
/// The conversation has no loop, the record does not hold its text, a value
/// is kept elsewhere, or the document does not compile.
pub fn loop_yaml(snapshot: &Snapshot) -> Result<String, String> {
    let plan = snapshot
        .plan
        .as_ref()
        .ok_or("this conversation has no loop to copy")?;
    let document = plan
        .bundle
        .clone()
        .ok_or("the record does not hold the plan's text, so it cannot be copied")?;
    if let Some((name, _)) = snapshot.fills.iter().find(|(_, f)| f.kept) {
        return Err(format!(
            "the value of `{name}` is kept elsewhere in the record, so the copy would not hold it"
        ));
    }
    let bundle = HarnessBundle {
        document,
        ..HarnessBundle::default()
    };
    document_of(&bundle, &fill_values(snapshot)).map_err(|problems| describe(&problems))
}
