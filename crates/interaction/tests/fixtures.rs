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
    /// (role, media types) of each message that came with attachments.
    #[serde(default)]
    media: Option<Vec<(String, Vec<Option<String>>)>>,
    /// (call id, action, title, intent, media types) of each tool call.
    #[serde(default)]
    calls: Option<Vec<CallExpect>>,
    /// (role, input, output, cache read, cost) of each message with usage.
    #[serde(default)]
    usage: Option<Vec<UsageExpect>>,
    /// (role, entry number, entry id) of each message the journal recorded.
    #[serde(default)]
    ids: Option<Vec<(String, u64, String)>>,
    /// (call id, started ms, duration ms) of each tool call.
    #[serde(default)]
    timing: Option<Vec<TimingExpect>>,
    /// (role, text, versions) of each message that lists versions, each
    /// version as (entry, cause, chosen).
    #[serde(default)]
    versions: Option<Vec<VersionsExpect>>,
    /// (role, author, files, mentions, mode) of each message that has any of
    /// them.
    #[serde(default)]
    facts: Option<Vec<FactsExpect>>,
    /// (tokens used, window) of the conversation's context.
    #[serde(default)]
    context: Option<(u64, Option<u64>)>,
    #[serde(default)]
    actions: Vec<ActionsExpect>,
    #[serde(default)]
    destination: Option<(Selection, Destination)>,
    /// The facts of the loop pane that the fixture pins, by name; see
    /// `pane_facts`.
    #[serde(default)]
    pane: Option<serde_json::Map<String, serde_json::Value>>,
    /// (thread, what, title, state, tool calls, last line) of each nested
    /// thread, in the order they were opened.
    #[serde(default)]
    threads: Option<Vec<ThreadFacts>>,
}

/// (call id, started ms, duration ms) of a tool call.
type TimingExpect = (String, Option<u64>, Option<u64>);
/// (role, text, versions) of a message, each version as (entry, cause, chosen).
type VersionsExpect = (String, String, Vec<(u64, Option<String>, bool)>);
/// (thread, what, title, state, tool calls, last line) of a nested thread.
type ThreadFacts = (String, String, String, String, u32, Option<String>);
/// (call id, action, title, intent, media types) of a tool call.
type CallExpect = (String, String, String, Option<String>, Vec<Option<String>>);
/// (role, author, files, mentions, mode) of a message.
type FactsExpect = (
    String,
    Option<String>,
    Vec<String>,
    Vec<String>,
    Option<String>,
);
/// (role, input, output, cache read, cost) of a message's usage.
type UsageExpect = (String, u64, u64, u64, Option<f64>);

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
        Part::Error { text, live: true } => format!("error (in flight): {text}"),
        Part::Error { text, .. } => format!("error: {text}"),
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
        Part::Approval {
            tool,
            state,
            by,
            connector,
            data_sharing,
            ..
        } => {
            let mut line = format!("approval: {tool} {}", label(state));
            if let Some(by) = by {
                line.push_str(&format!(" by {by}"));
            }
            if let Some(c) = connector {
                let asks = if c.asks { " (asks)" } else { "" };
                line.push_str(&format!(
                    " via {}/{}/{}{asks}",
                    c.service, c.account, c.tool
                ));
            }
            if let Some(d) = data_sharing {
                line.push_str(&format!(" sharing with {}", d.model));
                if let Some(allowed) = d.allowed {
                    line.push_str(&format!(" ({})", label(allowed)));
                }
            }
            line
        }
        Part::Moved {
            from,
            to,
            initiator,
            goal_cleared,
            ..
        } => format!(
            "moved: {} -> {to} by {}{}",
            from.as_deref().unwrap_or("-"),
            label(initiator),
            if *goal_cleared { " (goal cleared)" } else { "" }
        ),
        Part::Question {
            id,
            state,
            answer: None,
            ..
        } => format!("question: {id} {}", label(state)),
        Part::Question {
            id,
            state,
            answer: Some(answer),
            ..
        } => format!("question: {id} {}: {answer}", label(state)),
        Part::Goal { event, goal, .. } => format!(
            "goal: {} {}",
            label(event),
            goal.as_ref().map_or("-", |g| g.objective.as_str())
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

/// The loop pane as the facts a fixture pins, the same in every runner:
/// state, caption, main control, rows (number, name, state, stale), the
/// fields (name, filled or waiting, source or who), each for-each's counts
/// and listed items, and each row's actions; also the header's flags, the
/// menu, and per row the attempts, checks, author, time, prompt and done text.
fn pane_facts(pane: &sven_interaction::LoopPane) -> serde_json::Value {
    use serde_json::json;
    let fields: Vec<_> = pane
        .fields
        .iter()
        .map(|f| match &f.state {
            sven_interaction::pane::FieldState::Filled { source, .. } => {
                json!([f.name, "filled", label(source)])
            }
            sven_interaction::pane::FieldState::Waiting { who } => {
                json!([f.name, "waiting", who])
            }
        })
        .collect();
    let counts: serde_json::Map<_, _> = pane
        .rows
        .iter()
        .filter_map(|r| r.counts.as_ref().map(|c| (r, c)))
        .map(|(r, c)| {
            (
                r.name.clone(),
                json!([c.total, c.done, c.running, c.blocked, c.failed]),
            )
        })
        .collect();
    let items: serde_json::Map<_, _> = pane
        .rows
        .iter()
        .filter(|r| !r.items.is_empty())
        .map(|r| {
            let list: Vec<_> = r
                .items
                .iter()
                .map(|i| json!([i.id, label(i.state)]))
                .collect();
            (r.name.clone(), json!(list))
        })
        .collect();
    let actions: serde_json::Map<_, _> = pane
        .rows
        .iter()
        .map(|r| {
            let list: Vec<_> = r
                .actions
                .iter()
                .filter(|a| a.available)
                .map(|a| json!(label(a.action)))
                .collect();
            (r.name.clone(), json!(list))
        })
        .collect();
    let by_row = |fact: &dyn Fn(&sven_interaction::PaneRow) -> serde_json::Value| {
        pane.rows
            .iter()
            .map(|r| (r.name.clone(), fact(r)))
            .collect::<serde_json::Map<_, _>>()
    };
    let attempts = by_row(&|r| {
        json!(r
            .attempts
            .iter()
            .map(|a| json!([a.attempt, label(a.outcome), a.duration_ms, a.thread]))
            .collect::<Vec<_>>())
    });
    let checks = by_row(&|r| {
        json!(r
            .checks
            .iter()
            .map(|c| json!([c.name, label(c.verdict)]))
            .collect::<Vec<_>>())
    });
    let changed_by = by_row(&|r| json!(r.changed_by.map(label)));
    let changed_in = by_row(&|r| json!(r.changed_in));
    let time = by_row(&|r| json!(r.duration_ms));
    let prompt = by_row(&|r| json!(r.prompt));
    let done = by_row(&|r| json!(r.done));
    let not_checked = by_row(&|r| json!(r.not_checked));
    let menu: Vec<_> = pane
        .menu
        .iter()
        .map(|m| json!([label(m.action), m.available]))
        .collect();
    json!({
        "header": {
            "building": pane.header.building,
            "loading": pane.header.loading,
            "revision": pane.revision,
            "source": pane.source,
            "differs": pane.differs_from_source,
        },
        "menu": menu,
        "attempts": attempts,
        "checks": checks,
        "changed_by": changed_by,
        "changed_in": changed_in,
        "time": time,
        "prompt": prompt,
        "done": done,
        "not_checked": not_checked,
        "state": label(pane.header.state),
        "caption": pane.header.caption,
        "main": [label(pane.header.main.action), pane.header.main.label, pane.header.main.available],
        "rows": pane.rows.iter().map(|r| json!([r.number, r.name, label(r.state), r.stale])).collect::<Vec<_>>(),
        "fields": fields,
        "counts": counts,
        "items": items,
        "actions": actions,
    })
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
    if let Some(want) = &e.media {
        let got: Vec<(String, Vec<Option<String>>)> = snap
            .messages
            .iter()
            .filter(|m| !m.media.is_empty())
            .map(|m| {
                (
                    label(m.role),
                    m.media.iter().map(|a| a.media_type.clone()).collect(),
                )
            })
            .collect();
        assert_eq!(&got, want, "{name}: media");
    }
    if let Some(want) = &e.calls {
        use sven_interaction::snapshot::Part;
        let got: Vec<_> = snap
            .messages
            .iter()
            .flat_map(|m| m.parts.iter())
            .filter_map(|p| match p {
                Part::Tool(c) => {
                    let d = c.description.clone().expect("a described call");
                    Some((
                        c.call_id.clone(),
                        d.action,
                        d.title,
                        d.intent,
                        c.media.iter().map(|a| a.media_type.clone()).collect(),
                    ))
                }
                _ => None,
            })
            .collect();
        assert_eq!(&got, want, "{name}: calls");
    }
    if let Some(want) = &e.ids {
        let got: Vec<_> = snap
            .messages
            .iter()
            .filter_map(|m| Some((label(m.role), m.entry?, m.entry_id.clone()?)))
            .collect();
        assert_eq!(&got, want, "{name}: ids");
    }
    if let Some(want) = &e.versions {
        let got: Vec<_> = snap
            .messages
            .iter()
            .filter(|m| !m.versions.is_empty())
            .map(|m| {
                let versions = m
                    .versions
                    .iter()
                    .map(|v| (v.entry, v.cause.map(label), v.chosen))
                    .collect();
                (label(m.role), m.text(), versions)
            })
            .collect();
        assert_eq!(&got, want, "{name}: versions");
    }
    if let Some(want) = &e.facts {
        let got: Vec<FactsExpect> = snap
            .messages
            .iter()
            .filter(|m| {
                m.author.is_some()
                    || !m.files.is_empty()
                    || !m.mentions.is_empty()
                    || m.mode.is_some()
            })
            .map(|m| {
                (
                    label(m.role),
                    m.author.clone(),
                    m.files.clone(),
                    m.mentions.clone(),
                    m.mode.clone(),
                )
            })
            .collect();
        assert_eq!(&got, want, "{name}: facts");
    }
    if let Some(want) = &e.context {
        let got = snap.context.map(|c| (c.used, c.window));
        assert_eq!(got.as_ref(), Some(want), "{name}: context");
    }
    if let Some(want) = &e.timing {
        use sven_interaction::snapshot::Part;
        let got: Vec<_> = snap
            .messages
            .iter()
            .flat_map(|m| m.parts.iter())
            .filter_map(|p| match p {
                Part::Tool(c) => Some((c.call_id.clone(), c.started_ms, c.duration_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(&got, want, "{name}: timing");
    }
    if let Some(want) = &e.usage {
        let got: Vec<_> = snap
            .messages
            .iter()
            .filter_map(|m| {
                m.usage
                    .as_ref()
                    .map(|u| (label(m.role), u.input, u.output, u.cache_read, u.cost_usd))
            })
            .collect();
        assert_eq!(&got, want, "{name}: usage");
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
    if let Some(want) = &e.threads {
        let got: Vec<_> = snap
            .threads
            .iter()
            .map(|t| {
                (
                    t.thread.clone(),
                    label(t.what),
                    t.title.clone(),
                    label(t.state),
                    t.tool_calls,
                    t.last_line.clone(),
                )
            })
            .collect();
        assert_eq!(&got, want, "{name}: threads");
    }
    if let Some(want) = &e.changes {
        let got: Vec<(String, bool)> = changed_files(&snap)
            .into_iter()
            .map(|f| (f.path, f.reviewed))
            .collect();
        assert_eq!(&got, want, "{name}: changes");
    }
    if let Some(want) = &e.pane {
        let pane = sven_interaction::loop_pane(&snap, caps)
            .unwrap_or_else(|| panic!("{name}: the conversation has a plan but no pane"));
        let got = pane_facts(&pane);
        for (key, want) in want {
            let got = got.get(key).expect("a fact of the pane");
            // A map (counts, items, actions) pins only the rows it names.
            match want.as_object() {
                Some(rows) => {
                    for (row, want) in rows {
                        assert_eq!(got.get(row), Some(want), "{name}: pane {key} of {row}");
                    }
                }
                None => assert_eq!(got, want, "{name}: pane {key}"),
            }
        }
    } else {
        assert!(
            sven_interaction::loop_pane(&snap, caps).is_none(),
            "{name}: a conversation with no plan has no pane"
        );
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
