// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The committed JSON Schema of the plan view is exactly the one its types
//! produce, so a client that reads the schema reads what sven writes.
//!
//! `make generate/harness/plan-view-schema` rewrites the file (the ignored
//! test `write_the_plan_view_schema`).
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in stable interfaces between an
//! agent engine and the clients that draw it then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::PathBuf;

use sven_harness_spec::plan_view::{PlanView, PLAN_VIEW_SCHEMA};

fn generated() -> String {
    serde_json::to_string_pretty(&schemars::schema_for!(PlanView)).expect("the schema serializes")
        + "\n"
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("schema/plan-view.schema.json")
}

#[test]
fn the_committed_schema_matches_the_types() {
    assert_eq!(
        PLAN_VIEW_SCHEMA,
        generated(),
        "{} is stale: run `make generate/harness/plan-view-schema`",
        path().display()
    );
}

#[test]
#[ignore = "writes the schema (make generate/harness/plan-view-schema)"]
fn write_the_plan_view_schema() {
    std::fs::write(path(), generated()).expect("write the schema");
}
