// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The record of what a turn's tool calls came to, as bench verifies it:
//! `tool-results.txt` in the turn's artifact directory, one line per scripted
//! tool call of the turn, the calls of its sub-agents included,
//! `<tool call id> ok` or `<tool call id> error`, sorted, each line ended by
//! a newline.
//!
//! Which calls there were is read from the mock model's request log, which
//! the turn's whole process tree appends to as each of its models is asked
//! (a sub-agent runs as a process of its own and shares the script): every
//! `tool_result` the model was sent names the call it answers. A call is an
//! `error` when the run's own standard error says so (`success=false` on its
//! `[sven:tool:result]` line); a sub-agent's calls reach the parent's
//! standard error only as far as the parent's relay of them goes, which does
//! not wait for the last of them, so a call it never mentions is `ok`: a
//! sub-agent's failed call is also visible in its artifacts, which bench
//! verifies by digest.

use std::collections::{BTreeMap, BTreeSet};

/// The file a turn's record is left in.
pub const FILE: &str = "tool-results.txt";

/// The id of the call the mock model makes itself to load a tool the
/// request did not carry (`sven-model-mock`): not a call of the script.
const MODEL_LOAD_CALL: &str = "mock-load";

/// The `tool-results.txt` of a run whose standard error is `stderr` and
/// whose mock model's request log is `requests` (JSON lines).
#[must_use]
pub fn of_run(stderr: &str, requests: &str) -> String {
    let mut calls: BTreeMap<String, bool> = BTreeMap::new();
    for id in answered_calls(requests) {
        calls.insert(id, true);
    }
    for (id, ok) in reported_results(stderr) {
        calls.insert(id, ok);
    }
    calls.remove(MODEL_LOAD_CALL);
    calls
        .into_iter()
        .map(|(id, ok)| format!("{id} {}\n", if ok { "ok" } else { "error" }))
        .collect()
}

/// The ids of the calls whose results some request carried.
fn answered_calls(requests: &str) -> BTreeSet<String> {
    requests
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .flat_map(|request| request["messages"].as_array().cloned().unwrap_or_default())
        .filter(|message| message["kind"] == "tool_result")
        .filter_map(|message| message["id"].as_str().map(str::to_string))
        .collect()
}

/// The calls a run's standard error reports finished, with whether each succeeded.
fn reported_results(stderr: &str) -> Vec<(String, bool)> {
    stderr
        .lines()
        .filter(|line| {
            line.starts_with("[sven:tool:result] ")
                || line.starts_with("[sven:subagent:tool:result] ")
        })
        .filter_map(|line| Some((quoted(line, "id")?.to_string(), success(line)?)))
        .collect()
}

/// The value of `key="..."` in a result line (ids carry no quote).
fn quoted<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let after = line.split_once(&format!(" {key}=\""))?.1;
    after.split_once('"').map(|(value, _)| value)
}

/// Whether the line says `success=true`; the field comes before any output
/// the line quotes, so a call's own words cannot spoof it.
fn success(line: &str) -> Option<bool> {
    let after = line.split_once(" success=")?.1;
    match after.split_once(' ').map_or(after, |(word, _)| word) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request that carries the results of `ids`.
    fn request(ids: &[&str]) -> String {
        let messages: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({"role": "tool", "kind": "tool_result", "id": id, "text": "x"}))
            .collect();
        format!(
            "{}\n",
            serde_json::json!({"request": 2, "messages": messages})
        )
    }

    #[test]
    fn every_answered_call_is_one_sorted_line_and_the_models_own_load_is_not_one() {
        // The parent's request, and a sub-agent's of its own process.
        let requests = request(&["mock-load", "tc-b", "tc-c"]) + &request(&["tc-a"]);
        let stderr = "\
[sven:tool:result] id=\"mock-load\" name=\"tools\" success=true size=115
[sven:tool:result] id=\"tc-c\" name=\"read_file\" success=false output=\"read error\"
";
        assert_eq!(of_run(stderr, &requests), "tc-a ok\ntc-b ok\ntc-c error\n");
    }

    #[test]
    fn a_sub_agents_call_the_parent_never_heard_of_is_still_one_line() {
        let requests = request(&["tc-parent"]) + &request(&["tc-child"]);
        let stderr = "[sven:tool:result] id=\"tc-parent\" name=\"task\" success=true size=1\n";
        assert_eq!(of_run(stderr, &requests), "tc-child ok\ntc-parent ok\n");
    }

    #[test]
    fn a_failure_the_parent_saw_in_a_sub_agent_is_an_error() {
        let requests = request(&["tc-child"]);
        let stderr = "[sven:subagent:tool:result] handle_id=\"buf_0001\" id=\"tc-child\" name=\"shell\" success=false\n";
        assert_eq!(of_run(stderr, &requests), "tc-child error\n");
    }

    #[test]
    fn a_call_whose_output_says_success_true_is_still_an_error() {
        let stderr = "[sven:tool:result] id=\"tc-1\" name=\"shell\" success=false output=\"x success=true\"\n";
        assert_eq!(of_run(stderr, ""), "tc-1 error\n");
    }

    #[test]
    fn a_run_with_no_calls_leaves_an_empty_record() {
        assert_eq!(of_run("[sven:step:start] 1/1\n", ""), "");
    }
}
