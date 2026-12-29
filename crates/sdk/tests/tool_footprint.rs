// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for lean agent runtimes for its
// clients: fewer tokens per request, and training records that carry only
// what the model needs. If your team needs expertise in token-efficient tool
// design then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Spec: the tool definitions an agent is offered have a stated size.
//!
//! Every definition is sent on every request and sits in every training
//! record, so its cost is paid constantly. The ceilings below sit just above
//! the measured size: a definition that grows must raise its ceiling in the
//! same change, which makes the growth a decision rather than drift.
//!
//! Run with `--nocapture` to print the per-tool table that
//! `docs/internals/tool-definitions.md` records.

use std::sync::Arc;

use sven_model::ToolSchema;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{Engine, Toolset};
use sven_turn::ledger::schema_tokens;

/// Estimated tokens of every definition `Toolset::coding()` offers. Raised
/// from 3 195 when the coding set gained PDF search (`document_locate`,
/// ~300 tokens beside `document_convert`'s ~170), and from 3 520 when every
/// session gained standing goals (`update_goal` ~190, `set_goal` ~120), and
/// from 3 810 when the coding set gained joining clips into a film
/// (`join_videos` ~175), and from 3 990 when `task` gained isolated
/// worktree writers and per-action handles (~616 now), and from 4 170 when
/// it gained an API request tool (`http_request`, ~165), and from 4 340
/// when every tool took the optional intent a call is labelled by
/// (`sven_vocab::intent`, ~16 a tool), and from 4 705 when the system
/// prompt's advice about tools moved into the descriptions of the tools it
/// is about (shell, grep, skill, ask_question; the prompt no longer holds it),
/// and from 4 760 when every session gained the person's sub-agent policy
/// (`set_subagent_policy`, ~144; deferred where tools are, so a session that
/// defers pays only its summary), and from 4 905 when shell commands could
/// run in the background (`jobs` ~170, `shell`'s `background` ~65; `jobs` is
/// deferred, so a session that defers pays only its summary), and from
/// 5 155 when a session gained asking the person to connect an MCP server
/// (`connector_find` ~130, `connector_auth` ~172; both deferred, so a session
/// that defers pays only their summaries), and from 5 460 when a session
/// gained changing harness workflows by key path (`harness_edit` ~300,
/// `harness_read` ~95; both deferred), and from 5 790 when `harness_read`
/// learned to show where a run stands from its journal (~30), and from 5 820
/// when `task` learned to define a session role (`define`, ~36,
/// SL-SPEC-011 SUB-2), and from 5 860 when no tool cut an answer unsaid
/// (`shell` says where the whole output is kept and to pipe long commands,
/// `web_fetch` took `offset`, ~68 together), and from 5 930 when `tools` list
/// took a `regex` (~10), and from 5 940 when every session got the `loop`
/// tool that a conversation's loop is read, built and answered with
/// (SL-SPEC-014 P-18, ~620).
const CODING_CEILING: u32 = 6_560;
/// Estimated tokens of every definition `Toolset::research()` offers. Raised
/// from 2 390 for the same two goal tools, from 2 680 for the same growth of
/// `task`, from 2 850 for the same intent, from 3 070 for the same
/// advice moved out of the system prompt, and from 3 095 for the same
/// sub-agent policy, and from 3 250 for the same session role, and from 3 285
/// for the same shell notice and `web_fetch` offset, and from 3 330 for the
/// same `loop` tool (SL-SPEC-014 P-18, ~620).
const RESEARCH_CEILING: u32 = 3_945;

/// The definitions the model was offered on its first request.
async fn offered(toolset: Toolset, home: &std::path::Path) -> Vec<ToolSchema> {
    // Skills and sub-agent personas are read from the home directory; an
    // empty one keeps the measurement independent of who runs it.
    std::env::set_var("HOME", home);
    std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
    let provider = Arc::new(ScriptedMockProvider::new(vec![vec![
        sven_model::ResponseEvent::TextDelta("ok".into()),
        sven_model::ResponseEvent::Done,
    ]]));
    let engine = Engine::builder()
        .model_provider(Arc::clone(&provider) as Arc<_>)
        .toolset(toolset)
        .build()
        .expect("an engine builds");
    engine.agent("agent").send("hello").await.expect("a reply");
    let seen = provider.last_request.lock().unwrap().clone().unwrap();
    seen.tools
}

fn print_table(label: &str, schemas: &[ToolSchema]) {
    println!("{label}");
    let mut rows: Vec<_> = schemas
        .iter()
        .map(|s| (s.name.as_str(), schema_tokens(s)))
        .collect();
    rows.sort_by_key(|&(name, tokens)| (std::cmp::Reverse(tokens), name));
    for (name, tokens) in &rows {
        println!("  {name:<14} {tokens:>5}");
    }
    println!(
        "  {:<14} {:>5}",
        "total",
        rows.iter().map(|r| r.1).sum::<u32>()
    );
}

#[tokio::test]
async fn tool_definitions_stay_within_their_stated_size() {
    let home = tempfile::tempdir().unwrap();
    let coding = offered(Toolset::coding(), home.path()).await;
    let research = offered(Toolset::research(), home.path()).await;
    print_table("coding", &coding);
    print_table("research", &research);

    let coding_total: u32 = coding.iter().map(schema_tokens).sum();
    let research_total: u32 = research.iter().map(schema_tokens).sum();
    assert!(
        coding_total <= CODING_CEILING,
        "coding tool definitions cost ~{coding_total} tokens per request, ceiling {CODING_CEILING}; \
         shorten them or raise the ceiling deliberately"
    );
    assert!(
        research_total <= RESEARCH_CEILING,
        "research tool definitions cost ~{research_total} tokens per request, ceiling {RESEARCH_CEILING}"
    );
}
