// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Adversarial integration tests for sven.
//!
//! These tests exercise system-level concerns:
//!   * Conversation parsing under adversarial inputs (Category 6 continuations)
//!   * Tool policy enforcement under edge-case commands (Category 8 continuations)
//!   * Config loading under boundary inputs (Category 5 continuations)

use sven_bootstrap::{AgentConfig, Config};
use sven_session_store::parse_conversation;

// ── Category 6 continued: Conversation parsing adversarial ───────────────────

#[test]
fn adversarial_conversation_empty_does_not_panic() {
    let turns = parse_conversation("");
    let _ = turns;
}

#[test]
fn adversarial_conversation_only_user_sections_does_not_panic() {
    let md = "## User\nhello\n\n## User\nhello again\n";
    let turns = parse_conversation(md);
    let _ = turns;
}

#[test]
fn adversarial_conversation_missing_sven_section_does_not_panic() {
    let md = "## User\nhello\n";
    let turns = parse_conversation(md);
    let _ = turns;
}

#[test]
fn adversarial_conversation_very_long_message_does_not_panic() {
    let long_msg = "x".repeat(1_000_000);
    let md = format!("## User\n{long_msg}\n\n## Sven\nresponse\n");
    let turns = parse_conversation(&md);
    let _ = turns;
}

// ── Category 5 continued: Config adversarial at integration level ─────────────

#[test]
fn adversarial_config_default_is_valid_and_complete() {
    let cfg = Config::default();
    assert!(!cfg.model.provider.is_empty());
    assert!(!cfg.model.name.is_empty());
    assert!(cfg.agent.max_tool_rounds > 0);
}

#[test]
fn adversarial_config_zero_max_tool_rounds_accepted() {
    // Zero rounds is unusual but must be a valid config value.
    let cfg = AgentConfig {
        max_tool_rounds: 0,
        ..Default::default()
    };
    assert_eq!(cfg.max_tool_rounds, 0);
}

#[test]
fn adversarial_config_u32_max_tool_rounds_accepted() {
    let cfg = AgentConfig {
        max_tool_rounds: u32::MAX,
        ..Default::default()
    };
    assert_eq!(cfg.max_tool_rounds, u32::MAX);
}
