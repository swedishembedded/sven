// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent trajectories from which the exact
// prompt of every model request can be rebuilt, for its clients. If your team
// needs expertise in reproducible agent training data then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Spec: the default validator accepts a trajectory written before served
//! prompts were recorded; the opt-in strict validator refuses it and accepts
//! one that records them.

use atif::{validate_trajectory, validate_trajectory_strict, Trajectory, ValidationError};

/// A compacted session as sven v9.1.1 wrote it: a request without a prompt
/// digest and a history rewrite that says nothing of what replaced it.
const V9_1_1: &str = r#"{
  "schema_version": "ATIF-v1.7",
  "agent": {"name": "sven", "version": "9.1.1"},
  "steps": [
    {"step_id": 1, "source": "user", "message": "go"},
    {"step_id": 2, "source": "agent", "message": "ok",
     "metrics": {"prompt_tokens": 10, "completion_tokens": 1}},
    {"step_id": 3, "source": "system", "message": "context_rewritten: segment 1 (history)",
     "extra": {"sven": {"segment": 1, "rewritten": "history"}}},
    {"step_id": 4, "source": "agent", "message": "done",
     "metrics": {"prompt_tokens": 8, "completion_tokens": 1}}
  ]
}"#;

/// The same session as this build writes it.
const RECORDED: &str = r#"{
  "schema_version": "ATIF-v1.7",
  "agent": {"name": "sven", "version": "9.2.0"},
  "steps": [
    {"step_id": 1, "source": "user", "message": "go"},
    {"step_id": 2, "source": "agent", "message": "ok",
     "metrics": {"prompt_tokens": 10, "completion_tokens": 1,
       "extra": {"sven": {"prompt_sha256": "aa", "system_prompt": ["be brief"], "tool_digests": []}}}},
    {"step_id": 3, "source": "system", "message": "context_rewritten: segment 1 (history)",
     "extra": {"sven": {"segment": 1, "rewritten": "history", "kept": 0,
       "replaced_sha256": "bb", "replacement": [{"role": "user", "text": "notes"}]}}},
    {"step_id": 4, "source": "agent", "message": "done",
     "metrics": {"prompt_tokens": 8, "completion_tokens": 1,
       "extra": {"sven": {"prompt_sha256": "cc"}}}}
  ]
}"#;

fn parse(json: &str) -> Trajectory {
    serde_json::from_str(json).expect("a trajectory")
}

fn unrecorded(errors: &[ValidationError]) -> Vec<(u64, &'static str)> {
    errors
        .iter()
        .filter_map(|e| match e {
            ValidationError::ServedPromptUnrecorded { step_id, field } => Some((*step_id, *field)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_trajectory_of_the_previous_release_stays_valid_and_only_the_strict_check_refuses_it() {
    let old = parse(V9_1_1);
    assert_eq!(validate_trajectory(&old), Ok(()));
    let errors = validate_trajectory_strict(&old).expect_err("nothing rebuilds its prompts");
    assert_eq!(
        unrecorded(&errors),
        vec![
            (2, "prompt_sha256"),
            (2, "system_prompt"),
            (2, "tool_digests"),
            (3, "kept"),
            (3, "replaced_sha256"),
            (3, "replacement"),
            (4, "prompt_sha256"),
        ]
    );
}

#[test]
fn a_trajectory_that_records_served_prompts_passes_the_strict_check() {
    let recorded = parse(RECORDED);
    assert_eq!(validate_trajectory_strict(&recorded), Ok(()));

    // A system prompt rewritten without the next request naming it is refused.
    let mut json: serde_json::Value = serde_json::from_str(RECORDED).unwrap();
    json["steps"][2]["extra"]["sven"]["rewritten"] = "system".into();
    let errors = validate_trajectory_strict(&serde_json::from_value(json).unwrap())
        .expect_err("the new system prompt is not recorded");
    assert_eq!(unrecorded(&errors), vec![(4, "system_prompt")]);
}
