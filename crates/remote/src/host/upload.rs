// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The host's uploader: numbers every session's events, batches them and
//! posts them to the server in order, until the server stores them. Every
//! event passes its activity tracker on the way
//! ([`sven_control::activity`]): the activity events it makes go into the
//! same batch right after it, and each batch carries the host's status.
//! Nothing a session does waits for this: the tracker is a few maps, and
//! the process tree is measured at most every [`PROCESS_SAMPLE`].
//!
//! It uploads the conversations' journals too ([`super::journals`]): an
//! [`Upload::Journal`] says a conversation has entries the server lacks,
//! and they are uploaded before the batch that holds the events queued
//! after it, so a turn's entries reach the server before the event that ends
//! the turn. A journal the server does not take within [`HEARTBEAT`] stays
//! pending and the events go on: the host stays alive to the server.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use sven_control::activity::{ActivityTracker, Operation, ProcessResources};
use sven_control::presence::ClientKind;
use sven_control::remote::{EventBatch, EventEnvelope};
use sven_control::{ControlEvent, SessionState};
use sven_vocab::TraceContext;
use tokio::sync::mpsc;
use uuid::Uuid;

use sven_machines::AgentEvent;

use super::{SessionActor, MAX_BACKOFF};
use crate::client::{EnvironmentTaken, RemoteClient};

/// The most events one upload carries.
const BATCH_EVENTS: usize = 256;
/// The most image, artifact-reference and tool-output payload one upload gathers, so a batch of
/// image-carrying events stays under the server's 24 MB cap on an upload. One
/// event is never split: it goes alone, and the most one carries (four images
/// of 4 MiB, `sven_vocab::ShownImages`, and [`EVENT_TEXT_BYTES`]) is below the
/// cap.
const BATCH_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// The most of a tool's output an event carries: events are what a person
/// watches, and the conversation's journal brings the output whole, in parts.
const EVENT_TEXT_BYTES: usize = 1024 * 1024;
/// How long the uploader collects before sending what it has.
const BATCH_WINDOW: Duration = Duration::from_millis(150);
/// The longest the host goes without an upload: the server's sign that it is
/// alive (and, with `working`, which answers are still coming). Rare, so
/// thousands of idle hosts cost the server little; anything the host has to
/// say (a command it took, an event) goes at once and counts too.
const HEARTBEAT: Duration = Duration::from_secs(15);

pub(super) enum Upload {
    Event(Box<ControlEvent>),
    /// The highest command `seq` taken.
    Ack(u64),
    /// Background commands of a session run, or none does any more.
    Background {
        session: Uuid,
        running: bool,
    },
    /// The trace a session's turn runs under, or none any more: the events
    /// of that session are uploaded with the context as long as it is set
    /// ([`EventEnvelope::traceparent`]).
    Trace {
        session: Uuid,
        context: Option<TraceContext>,
    },
    /// The conversation's journal has entries the server may lack: they
    /// go before anything queued after this.
    Journal(Uuid),
    /// A restart of the host cut off an operation of a session, found as
    /// it opened again.
    Interrupted {
        session: Uuid,
        operation: Operation,
        resumable: bool,
    },
}

/// The most sessions whose trace is held at once; a session past it is
/// uploaded without one (the trace is for correlation, never for delivery).
const MAX_TRACED_SESSIONS: usize = 1024;

/// The longest a measurement of the process tree is reused: uploads can come
/// every 150 ms while a session streams, and reading `/proc` for each would
/// cost more than it tells.
pub(super) const PROCESS_SAMPLE: Duration = Duration::from_secs(15);

/// What the uploader says about the host in each batch's status.
pub(super) struct Telemetry {
    pub(super) client: ClientKind,
    /// Measures sven's own process tree; none where nothing is measured.
    pub(super) process: Option<Box<dyn FnMut() -> ProcessResources + Send>>,
}

/// Now, in milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Cuts the tool outputs of `event` to [`EVENT_TEXT_BYTES`]. An event the
/// server's request limit refuses would be sent again without an end.
fn bound_texts(event: &mut ControlEvent) {
    use sven_vocab::{SessionEvent, SubagentUpdate};
    let ControlEvent::Session { event, .. } = event else {
        return;
    };
    let texts: [Option<&mut String>; 2] = match event {
        SessionEvent::ToolCallFinished { output, .. } => [Some(output), None],
        SessionEvent::ResultShown { shown, raw, .. } => [Some(shown), raw.as_mut()],
        SessionEvent::SubagentEvent { update, .. } => match update {
            SubagentUpdate::ToolCallFinished { output, .. } => [Some(output), None],
            SubagentUpdate::ResultShown { shown, raw, .. } => [Some(shown), raw.as_mut()],
            _ => return,
        },
        _ => return,
    };
    for text in texts.into_iter().flatten() {
        if text.len() > EVENT_TEXT_BYTES {
            let left = text.len();
            text.truncate(text.floor_char_boundary(EVENT_TEXT_BYTES));
            text.push_str(&format!(
                "\n[{} more bytes: the conversation's record has them]",
                left - text.len()
            ));
        }
    }
}

/// What an upload counts of `upload` against [`BATCH_PAYLOAD_BYTES`]: the text,
/// images and artifact references of a finished tool call, the only events
/// that can be large.
fn payload_bytes(upload: &Upload) -> usize {
    match upload {
        Upload::Event(event) => match event.as_ref() {
            ControlEvent::Session {
                event:
                    sven_vocab::SessionEvent::ToolCallFinished {
                        output,
                        images,
                        artifacts,
                        ..
                    },
                ..
            } => {
                output.len()
                    + images.iter().map(|i| i.data.len()).sum::<usize>()
                    + artifacts
                        .iter()
                        .map(|a| a.uri.len() + a.name.len() + a.mime_type.len())
                        .sum::<usize>()
            }
            _ => 0,
        },
        Upload::Ack(_)
        | Upload::Background { .. }
        | Upload::Trace { .. }
        | Upload::Journal(_)
        | Upload::Interrupted { .. } => 0,
    }
}

/// Whether a person looks at the place where `event` appears and waits for
/// it: the echo of a key, or the answer to a click. It goes with whatever is
/// ready and never waits for company.
fn a_person_waits(event: &ControlEvent) -> bool {
    matches!(
        event,
        ControlEvent::TerminalOutput { .. }
            | ControlEvent::TerminalExited { .. }
            | ControlEvent::WorkspaceRead { .. }
    )
}

/// The next upload, or none once `until` passed or the host stopped. One that
/// is there already is taken whatever the time.
async fn next_until(
    rx: &mut mpsc::Receiver<Upload>,
    until: tokio::time::Instant,
) -> Option<Upload> {
    tokio::select! {
        biased;
        upload = rx.recv() => upload,
        () = tokio::time::sleep_until(until) => None,
    }
}

/// Numbers, batches and uploads events in order. A batch is sent again until
/// the server stores it, so nothing is lost while the server is away; the
/// server drops a `(run, seq)` it already has, so nothing is stored twice.
pub(super) async fn upload_loop(
    client: RemoteClient,
    mut rx: mpsc::Receiver<Upload>,
    run: Uuid,
    mut telemetry: Telemetry,
    journals: Option<super::journals::SharedJournals>,
) {
    // Numbered from 1 within this run; the server tells runs apart by `run`,
    // so a restarted host is never taken for one replaying old events.
    let mut next_seq = 1u64;
    // Only the sessions running now: a long-lived host sees many sessions
    // come and go, and none it no longer runs is kept or listed again.
    let mut running: HashSet<Uuid> = HashSet::new();
    // The trace of each session's turn in flight, bounded by the sessions
    // running (an entry goes with its turn, or when the session stops).
    let mut traces: std::collections::HashMap<Uuid, TraceContext> =
        std::collections::HashMap::new();
    let mut last_upload = Instant::now();
    // An upload that would have taken a batch over its payload bound, kept
    // to open the next one.
    let mut carried: Option<Upload> = None;
    let mut tracker = ActivityTracker::new();
    let mut process: Option<(Instant, ProcessResources)> = None;
    loop {
        let mut batch = EventBatch {
            run,
            events: Vec::new(),
            acked_through: None,
            working: Vec::new(),
            status: None,
        };
        let first = match carried.take() {
            Some(upload) => Ok(Some(upload)),
            None => tokio::time::timeout(HEARTBEAT, rx.recv()).await,
        };
        let mut journal_due: Vec<Uuid> = Vec::new();
        let mut take = |upload: Upload, batch: &mut EventBatch| {
            let mut push =
                |batch: &mut EventBatch,
                 event: ControlEvent,
                 traces: &std::collections::HashMap<Uuid, TraceContext>| {
                    let trace = match &event {
                        ControlEvent::Session { session_id, .. } => traces.get(session_id),
                        _ => None,
                    };
                    batch.events.push(EventEnvelope {
                        seq: next_seq,
                        traceparent: trace.map(TraceContext::traceparent),
                        tracestate: trace.and_then(|t| t.tracestate().map(str::to_string)),
                        event,
                    });
                    next_seq += 1;
                };
            match upload {
                Upload::Ack(seq) => batch.acked_through = Some(seq),
                Upload::Event(event) => {
                    let mut event = *event;
                    bound_texts(&mut event);
                    if let ControlEvent::SessionState { session_id, state } = &event {
                        if *state == SessionState::Running {
                            running.insert(*session_id);
                        } else {
                            running.remove(session_id);
                            traces.remove(session_id);
                        }
                    }
                    let made = tracker.observe(&event, now_ms());
                    push(batch, event, &traces);
                    for activity in made {
                        push(batch, ControlEvent::Activity(activity), &traces);
                    }
                }
                Upload::Trace { session, context } => match context {
                    Some(context)
                        if traces.len() < MAX_TRACED_SESSIONS || traces.contains_key(&session) =>
                    {
                        traces.insert(session, context);
                    }
                    Some(_) => {
                        tracing::warn!("event upload: too many traced sessions; one dropped")
                    }
                    None => {
                        traces.remove(&session);
                    }
                },
                Upload::Background { session, running } => {
                    tracker.background(session, running, now_ms());
                }
                Upload::Journal(session) => journal_due.push(session),
                Upload::Interrupted {
                    session,
                    operation,
                    resumable,
                } => push(
                    batch,
                    ControlEvent::Activity(tracker.interrupted(
                        session,
                        operation,
                        resumable,
                        now_ms(),
                    )),
                    &traces,
                ),
            }
        };
        let mut payload = 0;
        let mut journal_marked = false;
        match first {
            Ok(Some(upload)) => {
                payload += payload_bytes(&upload);
                journal_marked = matches!(upload, Upload::Journal(_));
                take(upload, &mut batch);
            }
            Ok(None) => return,
            Err(_) => {}
        }
        let mut until = tokio::time::Instant::now() + BATCH_WINDOW;
        while batch.events.len() < BATCH_EVENTS && (!batch.events.is_empty() || journal_marked) {
            if batch.events.iter().any(|e| a_person_waits(&e.event)) {
                until = tokio::time::Instant::now();
            }
            let Some(upload) = next_until(&mut rx, until).await else {
                break;
            };
            let weight = payload_bytes(&upload);
            if payload + weight > BATCH_PAYLOAD_BYTES {
                carried = Some(upload);
                break;
            }
            payload += weight;
            take(upload, &mut batch);
        }
        // A turn's journal entries go before the event that ends the turn.
        if let Some(journals) = &journals {
            let due = std::mem::take(&mut journal_due);
            if let Err(e) = journals.sync_all(due, HEARTBEAT).await {
                tracing::warn!("journal upload: {e:#}");
                return;
            }
        }
        // An upload at least every HEARTBEAT, idle or not, is how the server
        // knows this host is alive: a host that froze or lost its network
        // stops sending them, and its environment is let go.
        let heartbeat_due = last_upload.elapsed() >= HEARTBEAT;
        if batch.events.is_empty() && batch.acked_through.is_none() && !heartbeat_due {
            continue;
        }
        batch.working = running.iter().copied().collect();
        if let Some(measure) = telemetry.process.as_mut() {
            if process
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() >= PROCESS_SAMPLE)
            {
                process = Some((Instant::now(), measure()));
            }
        }
        batch.status = Some(tracker.status(
            telemetry.client,
            env!("CARGO_PKG_VERSION"),
            now_ms(),
            process.as_ref().map(|(_, figures)| figures.clone()),
        ));
        let mut backoff = Duration::from_millis(500);
        while let Err(e) = client.post_events(&batch).await {
            // Replaced: nothing more from this run is taken; the command
            // stream is refused too, and that stops the host.
            if e.downcast_ref::<EnvironmentTaken>().is_some() {
                tracing::warn!("event upload: {e:#}");
                return;
            }
            tracing::warn!("event upload: {e:#}");
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
        last_upload = Instant::now();
    }
}

impl SessionActor {
    pub(super) async fn send(&self, event: ControlEvent) {
        self.send_upload(Upload::Event(Box::new(event))).await;
    }

    pub(super) async fn send_upload(&self, upload: Upload) {
        let _ = self.context.uploads.send(upload).await;
    }

    pub(super) async fn upload(&self, event: AgentEvent, answer_id: Option<String>) {
        // The turn's journal entries reach the server before its end does.
        if matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. }) {
            self.journal_due().await;
        }
        let (part, offset) = self
            .parts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .place(answer_id.as_deref(), &event);
        self.send(ControlEvent::Session {
            session_id: self.id,
            event,
            answer_id,
            part,
            offset,
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::{SessionEvent, ToolImage};

    fn finished(output: &str, image_bytes: usize) -> Upload {
        Upload::Event(Box::new(ControlEvent::Session {
            session_id: Uuid::nil(),
            event: SessionEvent::ToolCallFinished {
                call_id: "c".into(),
                tool_name: "read_file".into(),
                output: output.into(),
                is_error: false,
                images: vec![ToolImage {
                    media_type: "image/png".into(),
                    data: "A".repeat(image_bytes),
                }],
                artifacts: Vec::new(),
            },
            answer_id: None,
            part: None,
            offset: None,
        }))
    }

    #[test]
    fn a_finished_call_weighs_its_text_and_images() {
        assert_eq!(payload_bytes(&finished("abc", 10)), 13);
        let mut with_artifact = finished("abc", 0);
        if let Upload::Event(event) = &mut with_artifact {
            if let ControlEvent::Session {
                event: SessionEvent::ToolCallFinished { artifacts, .. },
                ..
            } = event.as_mut()
            {
                artifacts.push(sven_vocab::ArtifactRef {
                    uri: "mcp-file://files/f1".into(),
                    name: "a.png".into(),
                    mime_type: "image/png".into(),
                    size: 5,
                });
            }
        }
        assert_eq!(payload_bytes(&with_artifact), 3 + 19 + 5 + 9);
        assert_eq!(payload_bytes(&Upload::Ack(3)), 0);
    }

    /// A tool's output of any length reaches the server's request limit in no
    /// event: the journal carries it.
    #[test]
    fn an_event_carries_the_start_of_a_long_output() {
        let Upload::Event(mut event) = finished(&"\u{f6}".repeat(20 * 1024 * 1024), 0) else {
            unreachable!()
        };
        bound_texts(&mut event);
        let size = serde_json::to_vec(&event).unwrap().len();
        assert!(size < EVENT_TEXT_BYTES + 1024, "{size}");
        let text = serde_json::to_string(&event).unwrap();
        assert!(text.contains("[40894464 more bytes: the conversation's record has them]"));
        let Upload::Event(mut short) = finished("short", 0) else {
            unreachable!()
        };
        let before = serde_json::to_value(&short).unwrap();
        bound_texts(&mut short);
        assert_eq!(serde_json::to_value(&short).unwrap(), before);
    }

    /// Every upload carries the host's status, and the activity its events
    /// make follows each of them in the same batch, numbered with the rest.
    #[tokio::test]
    async fn an_upload_carries_the_activity_of_its_events_and_the_hosts_status() {
        use sven_test_support::http::{Response, Server};
        let server = Server::start(|_| Response::new(204));
        let client = RemoteClient::new(&server.url(), "key").unwrap();
        let (tx, rx) = mpsc::channel(16);
        let session = Uuid::new_v4();
        tx.send(Upload::Event(Box::new(ControlEvent::SessionState {
            session_id: session,
            state: SessionState::Running,
        })))
        .await
        .unwrap();
        tx.send(Upload::Background {
            session,
            running: true,
        })
        .await
        .unwrap();
        tx.send(Upload::Interrupted {
            session,
            operation: Operation::Tool,
            resumable: false,
        })
        .await
        .unwrap();
        drop(tx);
        let telemetry = Telemetry {
            client: ClientKind::Hosted,
            process: Some(Box::new(|| ProcessResources::Unavailable {
                reason: "unsupported_platform".into(),
            })),
        };
        upload_loop(client, rx, Uuid::nil(), telemetry, None).await;
        let posted: Vec<serde_json::Value> = server
            .requests()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(posted.len(), 1, "{posted:?}");
        let batch = &posted[0];
        let kinds: Vec<(u64, &str)> = batch["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                let event = &e["event"];
                let kind = event["kind"]
                    .as_str()
                    .unwrap_or(event["type"].as_str().unwrap());
                (e["seq"].as_u64().unwrap(), kind)
            })
            .collect();
        assert_eq!(
            kinds,
            [
                (1, "session_state"),
                (2, "execution_started"),
                (3, "model_request_started"),
                (4, "interrupted"),
            ]
        );
        let status = &batch["status"];
        assert_eq!(status["client"], "hosted");
        assert_eq!(status["active"]["agent_task"], true);
        assert_eq!(status["active"]["background"], true);
        assert_eq!(status["process"]["state"], "unavailable");
        assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
    }

    /// The events of a session carry the context of its turn while one is set,
    /// and none after it ends or for another session.
    #[tokio::test]
    async fn events_carry_the_trace_of_their_sessions_turn_only_while_it_runs() {
        use sven_test_support::http::{Response, Server};
        let server = Server::start(|_| Response::new(204));
        let client = RemoteClient::new(&server.url(), "key").unwrap();
        let (tx, rx) = mpsc::channel(16);
        let (traced, other) = (Uuid::new_v4(), Uuid::new_v4());
        let context = TraceContext::parse(
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            Some("vendor=1"),
        )
        .unwrap();
        let said = |session_id| {
            Upload::Event(Box::new(ControlEvent::Session {
                session_id,
                event: sven_vocab::SessionEvent::TextDelta("x".into()),
                answer_id: None,
                part: None,
                offset: None,
            }))
        };
        for upload in [
            said(traced),
            Upload::Trace {
                session: traced,
                context: Some(context.clone()),
            },
            said(traced),
            said(other),
            Upload::Trace {
                session: traced,
                context: None,
            },
            said(traced),
        ] {
            tx.send(upload).await.unwrap();
        }
        drop(tx);
        let telemetry = Telemetry {
            client: ClientKind::Hosted,
            process: None,
        };
        upload_loop(client, rx, Uuid::nil(), telemetry, None).await;
        let posted: Vec<serde_json::Value> = server
            .requests()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        let events: Vec<&serde_json::Value> = posted
            .iter()
            .flat_map(|b| b["events"].as_array().unwrap())
            .collect();
        let carried: Vec<Option<&str>> = events
            .iter()
            .filter(|e| e["event"]["type"] == "session")
            .map(|e| e["traceparent"].as_str())
            .collect();
        assert_eq!(
            carried,
            [None, Some(context.traceparent().as_str()), None, None]
        );
        assert_eq!(events[1]["tracestate"], "vendor=1");
    }

    /// A key's echo goes at once, with what is ready; anything else waits for
    /// company as long as the window lasts.
    #[tokio::test(start_paused = true)]
    async fn a_batch_a_person_waits_for_takes_what_is_ready_and_no_time() {
        let echo = ControlEvent::TerminalOutput {
            terminal_id: "t1".into(),
            seq: 1,
            data: "bA==".into(),
        };
        assert!(a_person_waits(&echo));
        assert!(!a_person_waits(&ControlEvent::SessionState {
            session_id: Uuid::nil(),
            state: SessionState::Idle,
        }));
        let (tx, mut rx) = mpsc::channel(4);
        tx.send(Upload::Event(Box::new(echo))).await.unwrap();
        let start = tokio::time::Instant::now();
        assert!(next_until(&mut rx, start).await.is_some());
        assert!(next_until(&mut rx, start).await.is_none());
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(next_until(&mut rx, start + BATCH_WINDOW).await.is_none());
        assert!(start.elapsed() >= BATCH_WINDOW);
    }

    /// `working` names the sessions running when a batch is sent, and a
    /// session that stopped is no longer named.
    #[tokio::test]
    async fn a_batch_names_only_the_sessions_still_running() {
        use sven_test_support::http::{Response, Server};
        let server = Server::start(|_| Response::new(204));
        let client = RemoteClient::new(&server.url(), "key").unwrap();
        let (tx, rx) = mpsc::channel(16);
        let (stays, stops) = (Uuid::new_v4(), Uuid::new_v4());
        let state = |session_id, state| {
            Upload::Event(Box::new(ControlEvent::SessionState { session_id, state }))
        };
        let telemetry = Telemetry {
            client: ClientKind::Hosted,
            process: None,
        };
        let uploader = tokio::spawn(upload_loop(client, rx, Uuid::nil(), telemetry, None));
        tx.send(state(stays, SessionState::Running)).await.unwrap();
        tx.send(state(stops, SessionState::Running)).await.unwrap();
        tokio::time::sleep(BATCH_WINDOW * 3).await;
        tx.send(state(stops, SessionState::Idle)).await.unwrap();
        drop(tx);
        uploader.await.unwrap();
        let working: Vec<Vec<String>> = server
            .requests()
            .iter()
            .map(|r| {
                let batch: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                let mut ids: Vec<String> = batch["working"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| id.as_str().unwrap().to_string())
                    .collect();
                ids.sort();
                ids
            })
            .collect();
        let mut both = vec![stays.to_string(), stops.to_string()];
        both.sort();
        assert_eq!(working, [both, vec![stays.to_string()]]);
    }

    /// The worst result one event carries (four images at their bound) fits
    /// the server's cap alone, and two of them never share an upload.
    const _: () = assert!(BATCH_PAYLOAD_BYTES < 24 * 1024 * 1024);

    #[test]
    fn the_largest_event_fits_an_upload_and_two_of_them_do_not_share_one() {
        let worst = finished(
            "",
            sven_vocab::MAX_IMAGES * sven_vocab::MAX_IMAGE_BASE64_BYTES,
        );
        let weight = payload_bytes(&worst);
        assert!(weight <= BATCH_PAYLOAD_BYTES);
        assert!(2 * weight > BATCH_PAYLOAD_BYTES);
    }
}
