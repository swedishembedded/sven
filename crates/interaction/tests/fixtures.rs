// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The shared fixtures (SL-SPEC-004 VER-1): each file of `fixtures/` is a
//! record (entries, frames, the person's own messages) and what every
//! surface must show for it. Other clients run the same files through the
//! WebAssembly build.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use sven_interaction::actions::{Action, Capabilities, Destination, Selection};
use sven_interaction::snapshot::Connection;
use sven_interaction::{
    available_actions, changed_files, entities, resolve_destination, summary, work_tree, Frame,
    Model, Source,
};
use sven_journal::{Body, Entry, Writer, MAIN_THREAD};

#[derive(Deserialize)]
struct Fixture {
    #[allow(dead_code)]
    description: String,
    source: String,
    #[serde(default)]
    capabilities: Option<Capabilities>,
    steps: Vec<Step>,
    expect: Expect,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "snake_case")]
enum Step {
    Entries(Vec<EntryIn>),
    Frames(Vec<Frame>),
    Sent {
        answer: Option<String>,
        text: String,
    },
    Connection(Connection),
}

#[derive(Deserialize, Clone)]
struct EntryIn {
    seq: u64,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    thread: Option<String>,
    body: Body,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Expect {
    /// (role, text, state) of each message, in order.
    #[serde(default)]
    messages: Option<Vec<(String, String, String)>>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    attention: Option<Vec<String>>,
    #[serde(default)]
    stale: Option<bool>,
    #[serde(default)]
    model: Option<String>,
    /// (kind, state) of each entity, in order.
    #[serde(default)]
    entities: Option<Vec<(String, String)>>,
    /// Each error, compaction, task list and delegated work in the
    /// messages, in order, as `note()` describes it.
    #[serde(default)]
    notes: Option<Vec<String>>,
    /// (depth, label, state) of each row of the work tree, in order.
    #[serde(default)]
    work: Option<Vec<(u8, String, String)>>,
    /// (path, reviewed) of each changed file, in order.
    #[serde(default)]
    changes: Option<Vec<(String, bool)>>,
    #[serde(default)]
    actions: Vec<ActionsExpect>,
    #[serde(default)]
    destination: Option<(Selection, Destination)>,
}

#[derive(Deserialize)]
struct ActionsExpect {
    selection: Selection,
    #[serde(default)]
    available: Vec<Action>,
    /// Not available, each with the reason given.
    #[serde(default)]
    unavailable: Vec<(Action, String)>,
}

fn entry(e: &EntryIn) -> Entry {
    Entry {
        conversation: "c1".into(),
        thread: e.thread.clone().unwrap_or_else(|| MAIN_THREAD.into()),
        seq: e.seq,
        writer: Writer::host("h1"),
        at_ms: 1_766_000_000_000 + e.seq,
        answer_id: e.answer.clone(),
        body: e.body.clone(),
    }
}

fn run(model: &mut Model, steps: &[Step]) {
    for step in steps {
        match step {
            Step::Entries(es) => model.apply_entries(&es.iter().map(entry).collect::<Vec<_>>()),
            Step::Frames(fs) => model.apply_frames(fs),
            Step::Sent { answer, text } => model.sent(answer.as_deref(), text),
            Step::Connection(c) => model.connection(*c),
        }
    }
}

/// A note part in words, the same in every fixture runner.
fn note(part: &sven_interaction::snapshot::Part) -> Option<String> {
    use sven_interaction::snapshot::Part;
    Some(match part {
        Part::Error { text } => format!("error: {text}"),
        Part::Compaction {
            tokens_before,
            tokens_after,
            ..
        } => format!("compaction: {tokens_before} -> {tokens_after}"),
        Part::Todos { items } => format!(
            "todos: {}",
            items
                .iter()
                .map(|i| format!("{} ({})", i.content, label(&i.status)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Part::Delegated {
            to, task, status, ..
        } => format!("delegated: {to} {task} {status}"),
        _ => return None,
    })
}

fn label(v: impl serde::Serialize) -> String {
    serde_json::to_value(v)
        .unwrap()
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn check(path: &Path) {
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let fixture: Fixture = serde_json::from_str(&std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let source = match fixture.source.as_str() {
        "record" => Source::Record,
        "events" => Source::Events,
        other => panic!("{name}: source {other}"),
    };
    let caps = fixture.capabilities.unwrap_or_else(Capabilities::all);
    let mut model = Model::main(source);
    run(&mut model, &fixture.steps);
    let snap = model.snapshot().clone();
    let e = &fixture.expect;

    if let Some(want) = &e.messages {
        let got: Vec<(String, String, String)> = snap
            .messages
            .iter()
            .map(|m| (label(m.role), m.text(), label(m.state)))
            .collect();
        assert_eq!(&got, want, "{name}: messages");
    }
    if let Some(want) = &e.summary {
        assert_eq!(&summary(&snap).text, want, "{name}: summary");
    }
    if let Some(want) = &e.attention {
        let got: Vec<String> = snap.attention.iter().map(|a| a.id()).collect();
        assert_eq!(&got, want, "{name}: attention");
    }
    if let Some(want) = e.stale {
        assert_eq!(snap.stale, want, "{name}: stale");
    }
    if let Some(want) = &e.model {
        assert_eq!(snap.settings.model.as_ref(), Some(want), "{name}: model");
    }
    if let Some(want) = &e.entities {
        let got: Vec<(String, String)> = entities(&snap)
            .iter()
            .map(|x| (label(x.kind), x.state.clone()))
            .collect();
        assert_eq!(&got, want, "{name}: entities");
    }
    if let Some(want) = &e.notes {
        let got: Vec<String> = snap
            .messages
            .iter()
            .flat_map(|m| m.parts.iter())
            .filter_map(note)
            .collect();
        assert_eq!(&got, want, "{name}: notes");
    }
    if let Some(want) = &e.work {
        let got: Vec<(u8, String, String)> = work_tree(&snap)
            .into_iter()
            .map(|r| (r.depth, r.label, r.state))
            .collect();
        assert_eq!(&got, want, "{name}: work");
    }
    if let Some(want) = &e.changes {
        let got: Vec<(String, bool)> = changed_files(&snap)
            .into_iter()
            .map(|f| (f.path, f.reviewed))
            .collect();
        assert_eq!(&got, want, "{name}: changes");
    }
    for a in &e.actions {
        let got = available_actions(&snap, &a.selection, caps);
        for want in &a.available {
            let found = got.iter().find(|x| x.action == *want);
            assert!(
                found.is_some_and(|x| x.available),
                "{name}: {want:?} should be available in {got:?}"
            );
        }
        for (want, reason) in &a.unavailable {
            let found = got.iter().find(|x| x.action == *want);
            assert!(
                found.is_some_and(|x| !x.available && x.reason.as_deref() == Some(reason.as_str())),
                "{name}: {want:?} should be unavailable because {reason:?}, got {got:?}"
            );
        }
    }
    if let Some((selection, want)) = &e.destination {
        assert_eq!(
            &resolve_destination(&snap, selection),
            want,
            "{name}: destination"
        );
    }

    // JNL-15: delivering every entry again changes nothing.
    if source == Source::Record {
        let entries: Vec<Step> = fixture
            .steps
            .iter()
            .filter(|s| matches!(s, Step::Entries(_)))
            .cloned()
            .collect();
        run(&mut model, &entries);
        assert_eq!(
            model.snapshot(),
            &snap,
            "{name}: a repeated delivery changed the snapshot"
        );
    }
}

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no fixtures in {}", dir.display());
    paths
}

#[test]
fn every_fixture_gives_what_every_surface_must_show() {
    for path in fixtures() {
        check(&path);
    }
}
