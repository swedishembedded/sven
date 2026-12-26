// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that show exactly
// what a model was asked, for its clients. If your team needs expertise in
// training-grade agent records then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec: the journal records the system prompt and the tools a thread's
//! requests are sent with, whole, once for the first request and again only
//! when either changes. An unchanged long text is stored once.

use serde_json::{json, Value};
use sven_journal::{read, Body, Content, Journal, JournalReader, Kept, Writer};
use sven_vocab::ledger::RequestBreakdown;
use sven_vocab::served_prompt::ServedPrompt;
use sven_vocab::SessionEvent;

const CONVERSATION: &str = "c1";

/// The closing event of a request that was served `served`.
fn request(model: &str, served: ServedPrompt) -> SessionEvent {
    SessionEvent::TokenUsage {
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        cache_read_total: 0,
        cache_write_total: 0,
        max_tokens: 0,
        max_output_tokens: 0,
        cost_usd: None,
        breakdown: Some(Box::new(RequestBreakdown {
            requested_model: Some(model.into()),
            served: Some(served),
            ..RequestBreakdown::default()
        })),
    }
}

fn tool(name: &str) -> Value {
    json!({"name": name, "description": "d", "parameters": {"type": "object"}})
}

fn served(system: Option<&str>, tools: Option<&[&str]>, defined: &[&str]) -> ServedPrompt {
    ServedPrompt {
        sha256: "00".into(),
        system: system.map(|text| vec![text.to_string()]),
        tools: tools.map(|names| names.iter().map(|n| format!("digest-{n}")).collect()),
        tool_definitions: defined.iter().map(|n| tool(n)).collect(),
    }
}

/// Each recorded context as (model, system texts, tool names).
fn contexts(root: &std::path::Path) -> Vec<(Option<String>, Vec<String>, Vec<String>)> {
    let reader = JournalReader::new(root, CONVERSATION);
    let text = |content: &Content| match reader.kept(content).unwrap() {
        Kept::Text(text) => text,
        other => panic!("not kept: {other:?}"),
    };
    read(root, CONVERSATION)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.body {
            Body::RequestContext {
                model,
                system,
                tools,
            } => {
                let tools: Vec<Value> = serde_json::from_str(&text(tools)).unwrap();
                let names = tools
                    .iter()
                    .map(|t| t["name"].as_str().unwrap().to_string())
                    .collect();
                Some((model.clone(), system.iter().map(&text).collect(), names))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_prompt_and_tools_are_recorded_whole_where_they_change() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), CONVERSATION, Writer::host("run")).unwrap();
    let long = "rules ".repeat(5_000);
    for event in [
        request(
            "m",
            served(Some(&long), Some(&["shell", "grep"]), &["shell", "grep"]),
        ),
        // Nothing changed.
        request("m", served(None, None, &[])),
        // One tool is new; the request names every tool but defines the new one.
        request(
            "m",
            served(None, Some(&["shell", "grep", "edit"]), &["edit"]),
        ),
        request("m", served(Some("short"), None, &[])),
        // The session was built again: its first request defines every tool.
        request(
            "n",
            served(Some("short"), Some(&["grep", "shell"]), &["grep", "shell"]),
        ),
        // Counters of a request in progress say nothing of its prompt.
        SessionEvent::TokenUsage {
            input: 5,
            output: 1,
            cache_read: 0,
            cache_write: 0,
            cache_read_total: 0,
            cache_write_total: 0,
            max_tokens: 0,
            max_output_tokens: 0,
            cost_usd: None,
            breakdown: None,
        },
    ] {
        journal.record_event(&event).unwrap();
    }
    let names = |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).into()).collect() };
    let (m, n) = (Some("m".to_string()), Some("n".to_string()));
    assert_eq!(
        contexts(dir.path()),
        [
            (m.clone(), vec![long.clone()], names(&["shell", "grep"])),
            (m.clone(), vec![long], names(&["shell", "grep", "edit"])),
            (m, names(&["short"]), names(&["shell", "grep", "edit"])),
            (n, names(&["short"]), names(&["grep", "shell"])),
        ]
    );
    let payloads = std::fs::read_dir(dir.path().join(CONVERSATION).join("payloads")).unwrap();
    assert_eq!(payloads.count(), 1, "the long prompt is stored once");
}

/// A release before this entry skips it, as every kind it does not know.
#[test]
fn the_entry_is_spelled_as_documented() {
    let body = Body::RequestContext {
        model: None,
        system: vec![Content::text("s")],
        tools: Content::text("[]"),
    };
    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        json!({"kind": "request_context", "system": [{"form": "inline", "text": "s"}],
            "tools": {"form": "inline", "text": "[]"}})
    );
}
