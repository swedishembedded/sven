// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

// Written by `cargo test -p sven-content --test files -- --ignored --exact
// write_the_list` from the files under `content/`; the test beside it fails
// when this list is not the directory.

/// Every built-in file, by its path under `content/`.
#[rustfmt::skip]
pub static FILES: &[(&str, &[u8])] = &[
    ("agents/build-specialist.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/build-specialist.md"))),
    ("agents/cra-analyst.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/cra-analyst.md"))),
    ("agents/evaluator.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/evaluator.md"))),
    ("agents/explorer.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/explorer.md"))),
    ("agents/implementer.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/implementer.md"))),
    ("agents/planner.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/planner.md"))),
    ("agents/researcher.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/researcher.md"))),
    ("agents/reviewer.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/reviewer.md"))),
    ("agents/test-engineer.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/test-engineer.md"))),
    ("agents/zephyr-engineer.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/agents/zephyr-engineer.md"))),
    ("commands/cra-evidence.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/cra-evidence.md"))),
    ("commands/explain-build-log.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/explain-build-log.md"))),
    ("commands/explore.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/explore.md"))),
    ("commands/loop.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/loop.md"))),
    ("commands/plan.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/plan.md"))),
    ("commands/review.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/review.md"))),
    ("commands/zephyr/build.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/zephyr/build.md"))),
    ("commands/zephyr/test.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/commands/zephyr/test.md"))),
    ("loops/each-item/harness.yaml", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/loops/each-item/harness.yaml"))),
    ("loops/plan-build-check/harness.yaml", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/loops/plan-build-check/harness.yaml"))),
    ("skills/cra/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/cra/SKILL.md"))),
    ("skills/explore/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/explore/SKILL.md"))),
    ("skills/loops/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/loops/SKILL.md"))),
    ("skills/loops/reference.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/loops/reference.md"))),
    ("skills/plan/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/plan/SKILL.md"))),
    ("skills/review/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/review/SKILL.md"))),
    ("skills/zephyr/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/SKILL.md"))),
    ("skills/zephyr/build/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/build/SKILL.md"))),
    ("skills/zephyr/config/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/config/SKILL.md"))),
    ("skills/zephyr/device/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/device/SKILL.md"))),
    ("skills/zephyr/explain/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/explain/SKILL.md"))),
    ("skills/zephyr/simulate/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/simulate/SKILL.md"))),
    ("skills/zephyr/test/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/test/SKILL.md"))),
    ("skills/zephyr/workspace/SKILL.md", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../content/skills/zephyr/workspace/SKILL.md"))),
];
