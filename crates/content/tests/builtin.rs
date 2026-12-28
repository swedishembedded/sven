// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Every built-in definition parses, and a fresh installation with an empty
//! home and no system roots offers the built-in commands (SL-SPEC-011
//! phase 1 exit).

use sven_catalog::{resolve, Facts, Kind, Readiness};
use sven_workspace::{discover_definitions, BuiltinContent, Roots};

#[test]
fn every_built_in_parses_and_review_is_ready_in_an_empty_home() {
    let builtin = BuiltinContent::from_static(sven_content::FILES);
    let empty = tempfile::TempDir::new().unwrap();
    let found = discover_definitions(&Roots {
        project_root: Some(empty.path()),
        home: Some(empty.path()),
        include_system: false,
        workspace_children: false,
        builtin: Some(&builtin),
    });
    assert!(found.refused.is_empty(), "{:?}", found.refused);

    let facts = Facts {
        effects: ["read_file".to_string()].into(),
        ..Facts::default()
    };
    let generation = resolve(found.candidates(), &facts, 1);
    let review = generation
        .find(Kind::Command, "sven:review")
        .expect("built in");
    assert_eq!(review.readiness, Readiness::Ready, "{:?}", review.refusals);
    assert!(review.bare, "nothing else holds /review");
    assert!(generation.find(Kind::Agent, "reviewer").is_some());
    assert!(generation.find(Kind::Skill, "review").is_some());
}

#[test]
fn a_hosted_chat_explains_a_log_and_greys_the_build_with_a_move() {
    let builtin = BuiltinContent::from_static(sven_content::FILES);
    let empty = tempfile::TempDir::new().unwrap();
    let found = discover_definitions(&Roots {
        project_root: Some(empty.path()),
        builtin: Some(&builtin),
        ..Roots::default()
    });
    let hosted = Facts {
        effects: ["read_file".to_string(), "network_access".to_string()].into(),
        hosted: true,
        remote: true,
        signed_in: true,
        ..Facts::default()
    };
    let generation = resolve(found.candidates(), &hosted, 1);
    let explain = generation.find(Kind::Command, "explain-build-log").unwrap();
    assert_eq!(explain.readiness, Readiness::Ready);
    match &generation
        .find(Kind::Command, "sven:zephyr/build")
        .unwrap()
        .readiness
    {
        Readiness::Unavailable { r#move, .. } => {
            assert_eq!(r#move, &Some(sven_catalog::Move::MoveToCloudEnvironment));
        }
        other => panic!("{other:?}"),
    }
}
