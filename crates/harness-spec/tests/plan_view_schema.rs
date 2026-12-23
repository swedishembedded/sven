// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The committed JSON Schema of the plan view is exactly the one its types
//! produce, so a client that reads the schema reads what sven writes.
//!
//! `--bless` as a command-line argument (`make generate/harness/plan-view-schema`)
//! rewrites the file. This is a `harness = false` binary so that switch is a
//! real flag; the libtest arguments `cargo test` forwards are ignored.
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in stable interfaces between an
//! agent engine and the clients that draw it then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::PathBuf;

use sven_harness_spec::plan_view::{PlanView, PLAN_VIEW_SCHEMA};

fn main() {
    let bless = std::env::args().skip(1).any(|arg| arg == "--bless");
    let generated = serde_json::to_string_pretty(&schemars::schema_for!(PlanView))
        .expect("the schema serializes")
        + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("schema/plan-view.schema.json");
    if bless {
        std::fs::write(&path, &generated).expect("write the schema");
        println!("wrote {}", path.display());
    } else {
        assert_eq!(
            PLAN_VIEW_SCHEMA,
            generated,
            "{} is stale: run `make generate/harness/plan-view-schema`",
            path.display()
        );
        println!("plan_view_schema: the committed schema matches the types");
    }
}
