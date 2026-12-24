// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: an input or output can be an artifact version, `{id, digest}`. The
//! host resolves an input to a local file through the resolver it was given
//! and checks its digest before anything runs; templates read the artifact's
//! `id`, `digest` and resolved `path`. An output written as a workspace path
//! is returned as the artifact of that file, with its digest.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in passing versioned files
//! between automated runs then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sven_model_mock::FailingMockProvider;
use sven_sdk::{ArtifactDirectory, CallError, Engine, RunOptions};

const CONVERT: &str = r#"
api_version: "2"
name: convert
inputs: { drawing: artifact }
execution: { limits: { model_turns: 1 } }
workflow:
  - name: copy
    command:
      run: cp "$DRAWING" out.txt && echo "$ID"
      env: { DRAWING: "{{ inputs.drawing.path }}", ID: "{{ inputs.drawing.id }}" }
outputs:
  converted: { type: artifact, value: out.txt }
  seen: { type: string, value: "{{ tasks.copy.output.stdout }}" }
"#;

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn engine() -> Engine {
    Engine::builder()
        .model_provider(Arc::new(FailingMockProvider::new("no model turn")) as Arc<_>)
        .build()
        .unwrap()
}

#[tokio::test]
async fn an_artifact_input_resolves_to_a_file_and_a_path_output_becomes_an_artifact() {
    let store = tempfile::tempdir().unwrap();
    std::fs::write(store.path().join("drawing-7"), b"lines").unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let input = json!({ "drawing": { "id": "drawing-7", "digest": digest(b"lines") } });
    let mut run = engine()
        .load_harness_from_str(CONVERT)
        .unwrap()
        .start(input)
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap()
        .with_artifact_resolver(Arc::new(ArtifactDirectory::new(store.path())));
    let outcome = tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    let Some(Ok(value)) = outcome.result else {
        panic!("{:?}", outcome.result)
    };
    assert_eq!(value["seen"].as_str().map(str::trim), Some("drawing-7"));
    let converted = &value["converted"];
    assert_eq!(converted["digest"], digest(b"lines"), "{value}");
    assert_eq!(converted["path"], "out.txt");
    assert!(converted["id"].as_str().is_some_and(|id| !id.is_empty()));
}

#[tokio::test]
async fn an_artifact_whose_bytes_do_not_match_its_digest_is_refused_before_the_run() {
    let store = tempfile::tempdir().unwrap();
    std::fs::write(store.path().join("drawing-7"), b"changed").unwrap();
    let workspace = tempfile::tempdir().unwrap();
    for resolver in [true, false] {
        let input: Value = if resolver {
            json!({ "drawing": { "id": "drawing-7", "digest": digest(b"lines") } })
        } else {
            // Without a resolver the host names the file in the workspace.
            std::fs::write(workspace.path().join("d.txt"), b"changed").unwrap();
            json!({ "drawing": { "id": "drawing-7", "digest": digest(b"lines"), "path": "d.txt" } })
        };
        let mut run = engine()
            .load_harness_from_str(CONVERT)
            .unwrap()
            .start(input)
            .unwrap()
            .in_workspace(workspace.path())
            .unwrap();
        if resolver {
            run = run.with_artifact_resolver(Arc::new(ArtifactDirectory::new(store.path())));
        }
        let refused = run.execute(RunOptions::new()).await.err();
        assert!(
            matches!(&refused, Some(CallError::Precondition(why)) if why.contains("drawing") && why.contains("digest")),
            "resolver {resolver}: {refused:?}"
        );
    }
}

#[test]
fn an_artifact_value_is_an_id_and_a_sha256_digest() {
    let harness = engine().load_harness_from_str(CONVERT).unwrap();
    let ok = json!({ "drawing": { "id": "d", "digest": digest(b"x") } });
    assert!(harness.validate_inputs(&ok).is_ok());
    for bad in [
        json!({ "drawing": "d.txt" }),
        json!({ "drawing": { "id": "", "digest": digest(b"x") } }),
        json!({ "drawing": { "id": "d", "digest": "md5:abc" } }),
        json!({ "drawing": { "id": "d", "digest": digest(b"x"), "size": 1 } }),
    ] {
        assert!(harness.validate_inputs(&bad).is_err(), "{bad}");
    }
}
