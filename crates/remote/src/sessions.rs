// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The sessions this host ran, kept so a restart of `sven rc` continues them
//! as they were.
//!
//! The server hands a session it asks this host to open the conversation so
//! far, but only as flat text: tool calls and their results are gone. The
//! host keeps each session's own conversation - every message, tool calls
//! included - after every finished turn, in
//! `<data dir>/sven/remote/sessions/<session id>.json`, owner-only (it holds
//! the conversation). On opening a session it has kept, it continues from
//! that, not from the flat text.
//!
//! It is also kept after every finished tool call, so a turn the host was
//! stopped in the middle of is not lost: [`reopen`] keeps the work it did,
//! reports a call that was cut off as interrupted (it may or may not have
//! taken effect, so it is never run again on its own), and names the
//! request the turn was answering, so the server asking again continues
//! that turn instead of starting it over. What was in flight (the turn,
//! each call started and not finished) is kept beside it ([`InFlight`]), so
//! a call cut off before any checkpoint held it is still known, and one that
//! only read is said to be safe to run again.

use std::path::{Path, PathBuf};

mod inflight;
mod loops;
pub use inflight::{mark_retry_safe, InFlight, InFlightCall, INTERRUPTED_SAFE_CALL};
pub use loops::{KeptLoop, KeptRun};

use sven_model::{Message, MessageContent, Role};
use sven_vocab::goal::Goal;
use sven_vocab::Notice;
use uuid::Uuid;

/// Where this user's kept sessions live.
#[must_use]
pub fn default_dir() -> Option<PathBuf> {
    sven_roots::data_dir().map(|dir| dir.join("sven").join("remote").join("sessions"))
}

/// The kept conversations of one host, by session id.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Where the sessions' journals (`sven-journal`) are kept: one
    /// directory per session under it. The journal is the conversation's
    /// append-only record; the kept conversation beside it (`<id>.json`) is
    /// what a restart reseeds the session from.
    #[must_use]
    pub fn journal_root(&self) -> PathBuf {
        self.dir.join("journal")
    }

    fn file(&self, session: Uuid) -> PathBuf {
        self.dir.join(format!("{session}.json"))
    }

    fn goal_file(&self, session: Uuid) -> PathBuf {
        self.dir.join(format!("{session}.goal.json"))
    }

    /// The standing goal kept for `session`, if any. A file that cannot be
    /// read is reported and treated as absent.
    #[must_use]
    pub fn load_goal(&self, session: Uuid) -> Option<Goal> {
        let path = self.goal_file(session);
        let text = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str(&text)
            .map_err(|e| {
                tracing::warn!("{} is not a kept goal ({})", path.display(), shape(&e));
            })
            .ok()
    }

    /// Keeps `goal` as `session`'s standing goal, or forgets it (`None`).
    ///
    /// # Errors
    ///
    /// The directory cannot be made, or the file written or removed.
    pub fn save_goal(&self, session: Uuid, goal: Option<&Goal>) -> anyhow::Result<()> {
        match goal {
            Some(goal) => {
                sven_config::write_private(&self.goal_file(session), &serde_json::to_string(goal)?)
            }
            None => remove(&self.goal_file(session)),
        }
    }

    /// The conversation kept for `session`, if any. A file that cannot be
    /// read is reported and treated as absent: the server's history is the
    /// fallback, never a guess.
    #[must_use]
    pub fn load(&self, session: Uuid) -> Option<Vec<Message>> {
        let path = self.file(session);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::warn!("{}: {e}", path.display());
                return None;
            }
        };
        match serde_json::from_str(&text) {
            Ok(messages) => Some(messages),
            Err(e) => {
                tracing::warn!(
                    "{} is not a kept session ({}); continuing from the server's history",
                    path.display(),
                    shape(&e)
                );
                None
            }
        }
    }

    /// Keeps `messages` as `session`'s conversation, replacing what was kept.
    ///
    /// # Errors
    ///
    /// The directory cannot be made or the file written.
    pub fn save(&self, session: Uuid, messages: &[Message]) -> anyhow::Result<()> {
        sven_config::write_private(&self.file(session), &serde_json::to_string(messages)?)
    }

    /// Forgets what was kept for `session`: its conversation was archived
    /// or deleted. Nothing kept is not an error.
    ///
    /// # Errors
    ///
    /// The file exists but cannot be removed.
    pub fn forget(&self, session: Uuid) -> anyhow::Result<()> {
        remove(&self.file(session))?;
        remove(&self.inflight_file(session))?;
        remove(&self.goal_file(session))?;
        self.forget_loop(session)?;
        match std::fs::remove_dir_all(self.journal_root().join(session.to_string())) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Forgets every kept session not used for `unused`, and returns how many
    /// went. Only kept sessions (`<uuid>.json`), their goals
    /// (`<uuid>.goal.json`) and their journals (`journal/<uuid>/`, by the
    /// time of their last entry) are touched; each counts on its own.
    pub fn prune(&self, unused: std::time::Duration) -> usize {
        self.prune_files(unused) + self.prune_journals(unused)
    }

    fn prune_journals(&self, unused: std::time::Duration) -> usize {
        let Ok(entries) = std::fs::read_dir(self.journal_root()) else {
            return 0;
        };
        let now = std::time::SystemTime::now();
        entries
            .flatten()
            .filter(|entry| {
                let path = entry.path();
                let is_kept = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| Uuid::parse_str(name).is_ok());
                let stale = std::fs::metadata(path.join("journal.jsonl"))
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|modified| {
                        now.duration_since(modified).unwrap_or_default() > unused
                    });
                is_kept && stale && std::fs::remove_dir_all(&path).is_ok()
            })
            .count()
    }

    fn prune_files(&self, unused: std::time::Duration) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let now = std::time::SystemTime::now();
        let mut pruned = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let is_kept = path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| {
                        let id = stem
                            .strip_suffix(".goal")
                            .or_else(|| stem.strip_suffix(".inflight"))
                            .or_else(|| stem.strip_suffix(".loop"))
                            .unwrap_or(stem);
                        Uuid::parse_str(id).is_ok()
                    });
            let stale = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| now.duration_since(modified).unwrap_or_default() > unused);
            if is_kept && stale && std::fs::remove_file(&path).is_ok() {
                pruned += 1;
            }
        }
        pruned
    }

    /// The directory, for messages.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Removes `path`; a file that is not there is already removed.
fn remove(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("{}: {e}", path.display())),
    }
}

/// What a session opens with: its own kept conversation when the host has
/// one ([`reopen`]ed), else what the server handed over.
#[must_use]
pub fn opening(kept: Option<Vec<Message>>, from_server: Vec<Message>) -> Reopened {
    kept.map_or(
        Reopened {
            history: from_server,
            unfinished: None,
        },
        reopen,
    )
}

/// What a tool call cut off by the host stopping answers.
pub use sven_session_store::inflight::INTERRUPTED_CALL;

/// What the host sends instead of a request it was already answering when
/// it stopped: the work above is that answer's, so far.
pub const CONTINUE_INTERRUPTED: &str = "(The answer to my last message was interrupted when \
the agent's host restarted. The tool calls and results above are from that attempt; a call \
marked interrupted may or may not have taken effect. Continue from where it stopped.)";

/// A kept conversation, ready to continue.
#[derive(Debug)]
pub struct Reopened {
    pub history: Vec<Message>,
    /// The request whose answer the host stopped in the middle of, if any.
    pub unfinished: Option<String>,
}

/// Prepares a kept conversation to continue: a turn that ended with the
/// model's answer is as it was; one that did not keeps its tool calls and
/// results, each call left without a result gets [`INTERRUPTED_CALL`], and
/// the request it was answering is named.
#[must_use]
pub fn reopen(mut history: Vec<Message>) -> Reopened {
    // A host notice is no request the person is waiting on: the turn ended
    // when the last word is the model's, whatever notices came after it, and
    // a turn a notice started has no request to ask again.
    let is_notice = |m: &Message| m.as_text().is_some_and(|t| Notice::parse(t).is_some());
    let Some(asked) = history.iter().rposition(|m| m.role == Role::User) else {
        return Reopened {
            history,
            unfinished: None,
        };
    };
    let answered = matches!(
        history.iter().rev().find(|m| !is_notice(m)),
        Some(Message { role: Role::Assistant, content, .. })
            if !matches!(content, MessageContent::ToolCall { .. })
    );
    if answered {
        return Reopened {
            history,
            unfinished: None,
        };
    }
    let unfinished = if is_notice(&history[asked]) {
        None
    } else {
        history[asked].as_text().map(str::to_string)
    };
    let results: std::collections::HashSet<String> = history[asked..]
        .iter()
        .filter_map(|m| match &m.content {
            MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let cut_off: Vec<String> = history[asked..]
        .iter()
        .filter_map(|m| match &m.content {
            MessageContent::ToolCall { tool_call_id, .. } if !results.contains(tool_call_id) => {
                Some(tool_call_id.clone())
            }
            _ => None,
        })
        .collect();
    history.extend(
        cut_off
            .into_iter()
            .map(|id| Message::tool_result(id, INTERRUPTED_CALL)),
    );
    Reopened {
        history,
        unfinished,
    }
}

/// Where and how a kept file failed to parse, never the parser's wording:
/// that quotes the value it met, which is the person's own text.
fn shape(e: &serde_json::Error) -> String {
    format!(
        "{:?} at line {} column {}",
        e.classify(),
        e.line(),
        e.column()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("sven-remote-sessions-{}", Uuid::new_v4()))
    }

    #[test]
    fn a_closed_session_is_forgotten_and_a_month_unused_one_pruned() {
        let dir = scratch();
        let store = SessionStore::new(&dir);
        let (closed, stale, recent) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let journal = |session: Uuid| store.journal_root().join(session.to_string());
        for session in [closed, stale, recent] {
            store.save(session, &[Message::user("hi")]).unwrap();
            sven_journal::Journal::open(
                &store.journal_root(),
                &session.to_string(),
                sven_journal::Writer::host("run"),
            )
            .unwrap()
            .record(sven_journal::Body::message(sven_journal::Role::User, "hi"))
            .unwrap();
        }
        let other = dir.join("notes.json");
        std::fs::write(&other, "{}").unwrap();

        store.forget(closed).unwrap();
        assert!(store.load(closed).is_none());
        assert!(!journal(closed).exists(), "its journal goes with it");
        store.forget(closed).expect("nothing kept is not an error");

        let month_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 24 * 60 * 60);
        for path in [
            store.file(stale),
            journal(stale).join("journal.jsonl"),
            other.clone(),
        ] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(month_ago)
                .unwrap();
        }
        assert_eq!(
            store.prune(std::time::Duration::from_secs(30 * 24 * 60 * 60)),
            2,
            "the stale conversation and its journal"
        );
        assert!(store.load(stale).is_none());
        assert!(!journal(stale).exists());
        assert!(store.load(recent).is_some(), "used recently: kept");
        assert!(journal(recent).exists());
        assert!(other.exists(), "only kept sessions are touched");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_kept_goal_comes_back_and_goes_with_its_session() {
        let dir = scratch();
        let store = SessionStore::new(&dir);
        let session = Uuid::new_v4();
        assert!(store.load_goal(session).is_none());
        let goal = Goal::new("goal-1".into(), "ship the release".into(), Some(20), None);
        store.save_goal(session, Some(&goal)).unwrap();
        assert_eq!(store.load_goal(session), Some(goal.clone()));
        store.save_goal(session, None).unwrap();
        assert!(store.load_goal(session).is_none());
        store
            .save_goal(session, None)
            .expect("nothing kept is not an error");

        store.save(session, &[Message::user("hi")]).unwrap();
        store.save_goal(session, Some(&goal)).unwrap();
        store.forget(session).unwrap();
        assert!(
            store.load_goal(session).is_none(),
            "forgotten with its session"
        );

        let stale = Uuid::new_v4();
        store.save_goal(stale, Some(&goal)).unwrap();
        let month_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(store.goal_file(stale))
            .unwrap()
            .set_modified(month_ago)
            .unwrap();
        assert_eq!(
            store.prune(std::time::Duration::from_secs(30 * 24 * 60 * 60)),
            1
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_kept_conversation_comes_back_whole_tool_calls_included_and_owner_only() {
        let dir = scratch();
        let store = SessionStore::new(&dir);
        let session = Uuid::new_v4();
        assert!(store.load(session).is_none());

        let messages = vec![
            Message::user("list files"),
            Message::tool_call("call_1", "list_dir", r#"{"path":"."}"#),
            Message::assistant("There is one file."),
        ];
        store.save(session, &messages).unwrap();
        let back = store.load(session).expect("kept");
        assert_eq!(
            serde_json::to_value(&back).unwrap(),
            serde_json::to_value(&messages).unwrap()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.file(session))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "a kept conversation is its owner's alone");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_session_opens_from_its_own_record_before_the_servers_flat_text() {
        let kept = vec![Message::user("a"), Message::assistant("b")];
        let flat = vec![Message::user("only text")];
        assert_eq!(opening(Some(kept.clone()), flat.clone()).history.len(), 2);
        assert_eq!(opening(None, flat).history.len(), 1);
    }

    #[test]
    fn an_unreadable_record_falls_back_to_the_server_rather_than_guessing() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let store = SessionStore::new(&dir);
        let session = Uuid::new_v4();
        std::fs::write(store.file(session), "not json").unwrap();
        assert!(store.load(session).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_finished_turn_reopens_as_it_was() {
        let kept = vec![Message::user("hi"), Message::assistant("hello")];
        let reopened = reopen(kept);
        assert_eq!(reopened.history.len(), 2);
        assert_eq!(reopened.unfinished, None);
    }

    /// A notice filed after the last answer asks nothing of the model, so it
    /// must not make the answered request look unfinished.
    #[test]
    fn a_notice_after_a_finished_turn_does_not_reopen_it() {
        let notice = Notice::new("job.finished", "done").unwrap();
        let kept = vec![
            Message::user("hi"),
            Message::assistant("hello"),
            Message::user(notice.frame()),
        ];
        let reopened = reopen(kept);
        assert_eq!(reopened.history.len(), 3);
        assert_eq!(reopened.unfinished, None);
    }

    #[test]
    fn a_turn_stopped_mid_run_keeps_its_work_and_never_reruns_a_cut_off_call() {
        let kept = vec![
            Message::user("hi"),
            Message::assistant("hello"),
            Message::user("deploy it"),
            Message::tool_call("c1", "shell", r#"{"cmd":"make build"}"#),
            Message::tool_result("c1", "built"),
            Message::tool_call("c2", "shell", r#"{"cmd":"make deploy"}"#),
        ];
        let reopened = reopen(kept);
        assert_eq!(reopened.unfinished.as_deref(), Some("deploy it"));
        assert_eq!(
            reopened.history.len(),
            7,
            "the work is kept, one result added"
        );
        match &reopened.history[6].content {
            MessageContent::ToolResult { tool_call_id, .. } => assert_eq!(tool_call_id, "c2"),
            other => panic!("expected the cut-off call's result, got {other:?}"),
        }
        let json = serde_json::to_string(&reopened.history[6]).unwrap();
        assert!(json.contains("interrupted"), "{json}");
        assert!(
            serde_json::to_string(&reopened.history[4])
                .unwrap()
                .contains("built"),
            "a finished call keeps its own result"
        );
    }
}
