// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the instruction
// catalog of an LLM coding agent from taxing every request for its clients.
// If your team needs expertise in agent context budgets then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Ranked search over the skills a session can load.
//!
//! The skills are ranked exactly as tools are: the same [`ToolRanker`], BM25 by
//! default, so a decision model re-ranking tool search can re-rank this too.
//! A skill is described to the ranker by its command and its whole description,
//! which is where the trigger phrases that say when to use it live.

use sven_tool_registry::{ToolDescriptor, ToolRanker};
use sven_workspace::SkillInfo;

/// The most skills one search returns.
pub(crate) const MAX_RESULTS: usize = 8;

/// The longest summary of a result, in characters.
const SUMMARY_CHARS: usize = 160;

/// The skills the model may discover: every skill of the session
/// (SL-SPEC-011 D-06).
pub(crate) fn discoverable(skills: &[SkillInfo]) -> Vec<&SkillInfo> {
    skills.iter().collect()
}

fn descriptor(skill: &SkillInfo) -> ToolDescriptor {
    ToolDescriptor::text(skill.command.clone(), &skill.description)
}

fn shorten(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= SUMMARY_CHARS {
        return line;
    }
    let cut: String = line.chars().take(SUMMARY_CHARS - 3).collect();
    format!("{}...", cut.trim_end())
}

/// The most skills an unknown name is answered with.
const NEAREST: usize = 3;

/// The commands of the few skills nearest to `name`, a name that is no
/// skill's: ranked by the words in it, so the answer stays short however
/// many skills there are; every skill when nothing is alike and there are
/// at most [`MAX_RESULTS`].
pub(crate) fn nearest(skills: &[SkillInfo], name: &str) -> Vec<String> {
    let candidates = discoverable(skills);
    let descriptors: Vec<ToolDescriptor> = candidates.iter().map(|s| descriptor(s)).collect();
    let words = name.replace(['_', '-', '/'], " ");
    let ranked: Vec<String> = sven_tool_registry::Bm25Ranker
        .rank_now(&words, &descriptors)
        .into_iter()
        .take(NEAREST)
        .map(|r| r.name)
        .collect();
    if ranked.is_empty() && candidates.len() <= MAX_RESULTS {
        // Nothing alike, but few enough to name them all.
        return candidates.iter().map(|s| s.command.clone()).collect();
    }
    ranked
}

/// The best [`MAX_RESULTS`] skills for `query`, as the tool's result text.
pub(crate) async fn search(ranker: &dyn ToolRanker, skills: &[SkillInfo], query: &str) -> String {
    let candidates = discoverable(skills);
    let descriptors: Vec<ToolDescriptor> = candidates.iter().map(|s| descriptor(s)).collect();
    let ranked = ranker.rank(query, &descriptors).await;
    let lines: Vec<String> = ranked
        .iter()
        .filter_map(|r| candidates.iter().find(|s| s.command == r.name))
        .take(MAX_RESULTS)
        .map(|s| {
            format!(
                "  <skill command=\"{}\" name=\"{}\">{}</skill>",
                s.command,
                s.name,
                shorten(&s.description)
            )
        })
        .collect();
    if lines.is_empty() {
        return format!(
            "(no skill matched \"{query}\"; {} skills exist, `action: \"list\"` shows them)",
            candidates.len()
        );
    }
    let matched = ranked
        .iter()
        .filter(|r| candidates.iter().any(|s| s.command == r.name))
        .count();
    let more = if matched > lines.len() {
        format!(
            "\n<!-- {} more skills matched and are not shown: refine the query, or call \
             skill(action=\"list\") for every skill -->",
            matched - lines.len()
        )
    } else {
        String::new()
    };
    format!(
        "<skills count=\"{}\" of=\"{}\">\n{}{more}\n</skills>",
        lines.len(),
        candidates.len(),
        lines.join("\n")
    )
}
