// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Small lookups the machine's handlers share: a primitive's words and
//! edges, a plan capability's bucket, a verdict's stored form.
//!
//! Swedish Embedded AB implements programmable, data-defined agent harnesses
//! for its clients. If your team needs expertise in declarative agent
//! workflow languages then you can procure our services by sending an email
//! to info@swedishembedded.com.

use sven_harness_spec::PlanPrimitive;
use sven_hsm::ToolCapability;
use sven_vocab::verify::VerifierVerdict;

/// A verdict's stored form: the word a template can address.
pub(super) fn verdict_text(verdict: &VerifierVerdict) -> String {
    match verdict {
        VerifierVerdict::Passed => "passed".to_string(),
        VerifierVerdict::Failed { reason } => format!("failed: {reason}"),
        VerifierVerdict::NeedsHuman { .. } => "needs_human".to_string(),
        VerifierVerdict::Unknown { reason } => format!("unknown: {reason}"),
    }
}

/// A primitive in words - the same word a `StepStarted` trace record and
/// its event carry.
pub(super) fn primitive_word(primitive: &PlanPrimitive) -> &'static str {
    match primitive {
        PlanPrimitive::Predict { .. } => "predict",
        PlanPrimitive::Agent { .. } => "agent",
        PlanPrimitive::Verify { .. } => "verify",
        PlanPrimitive::Assign { .. } => "assign",
        PlanPrimitive::Branch { .. } => "branch",
        PlanPrimitive::Delegate { .. } => "delegate",
        PlanPrimitive::Return { .. } => "return",
        PlanPrimitive::Fail { .. } => "fail",
        PlanPrimitive::Gate { .. } => "gate",
        PlanPrimitive::Publish { .. } => "publish",
        PlanPrimitive::Iterate { .. } => "iterate",
        PlanPrimitive::Person { .. } => "person",
    }
}

/// A verifier's kind in words - the identity a `Verified` record carries.
pub(super) fn verifier_word(spec: &sven_vocab::verify::VerifierSpec) -> &'static str {
    use sven_vocab::verify::VerifierSpec;
    match spec {
        VerifierSpec::FileExists { .. } => "file_exists",
        VerifierSpec::FileHash { .. } => "file_hash",
        VerifierSpec::JsonPredicate { .. } => "json_predicate",
        VerifierSpec::HttpPredicate { .. } => "http_predicate",
        VerifierSpec::Command { .. } => "command",
        VerifierSpec::AskHuman { .. } => "ask_human",
        VerifierSpec::All { .. } => "all",
        VerifierSpec::Any { .. } => "any",
        VerifierSpec::Unsupported => "unsupported",
    }
}

/// A primitive's `then` successor, if it has one.
pub(super) fn then_of(primitive: &PlanPrimitive) -> String {
    match primitive {
        PlanPrimitive::Predict { then, .. }
        | PlanPrimitive::Agent { then, .. }
        | PlanPrimitive::Verify { then, .. }
        | PlanPrimitive::Assign { then, .. }
        | PlanPrimitive::Delegate { then, .. } => then.clone(),
        PlanPrimitive::Gate { then, .. }
        | PlanPrimitive::Iterate { then, .. }
        | PlanPrimitive::Person { then, .. }
        | PlanPrimitive::Publish { then, .. } => then.clone(),
        PlanPrimitive::Branch { .. }
        | PlanPrimitive::Return { .. }
        | PlanPrimitive::Fail { .. } => String::new(),
    }
}

/// Where a primitive stores its result, if it stores one.
pub(super) fn store_as_of(primitive: &PlanPrimitive) -> Option<String> {
    match primitive {
        PlanPrimitive::Predict { store_as, .. }
        | PlanPrimitive::Agent { store_as, .. }
        | PlanPrimitive::Verify { store_as, .. }
        | PlanPrimitive::Delegate { store_as, .. } => store_as.clone(),
        _ => None,
    }
}

/// A plan capability name's kernel bucket; unknown names grant nothing.
pub(super) fn capability_by_name(name: &str) -> Option<ToolCapability> {
    match name {
        "ReadFile" => Some(ToolCapability::ReadFile),
        "WriteFile" => Some(ToolCapability::WriteFile),
        "DeleteFile" => Some(ToolCapability::DeleteFile),
        "ExecuteShell" => Some(ToolCapability::ExecuteShell),
        "NetworkAccess" => Some(ToolCapability::NetworkAccess),
        "GitOperation" => Some(ToolCapability::GitOperation),
        "RunVerifier" => Some(ToolCapability::RunVerifier),
        "ControlDevice" => Some(ToolCapability::ControlDevice),
        "SpawnChild" => Some(ToolCapability::SpawnChild),
        _ => None,
    }
}

/// The content of `text` when it is exactly one markdown code fence (with or
/// without a language tag) and nothing else but whitespace. Local models wrap
/// requested JSON this way; any other surrounding text is not stripped, so an
/// answer that talks around its object is still refused.
pub(super) fn unfenced(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix("```")?.strip_suffix("```")?;
    let (_tag, body) = inner.split_once('\n')?;
    Some(body.trim())
}
