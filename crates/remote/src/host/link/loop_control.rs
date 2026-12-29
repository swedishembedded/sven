// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering and watching
// long-running agent workflows from every tool an engineer works in, for its
// clients. If your team needs expertise in idempotent control of agent runs
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a front on this machine asks of a conversation's loop and journal
//! (SL-SPEC-002 PRO-5): the same loop commands the server sends, run by the
//! same session code ([`super::super::loops`]), and reads of the journal the
//! host numbers.
//!
//! A loop command's answer is its outcome in the journal: the
//! `command_accepted` or `command_refused` entry naming its request id. A
//! request id the journal already holds an outcome for is answered with that
//! outcome and not sent again, so a repeated command has one effect and one
//! answer, whichever front sent it first.

use std::time::Duration;

use serde::Serialize;
use sven_control::loops::{LoopCommand, LoopState};
use sven_control::ControlCommand;
use sven_journal::{Body, EntryId, RawEntry};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::{HostLink, Observed};

/// The longest a front waits for a loop command's outcome. Every command
/// the host takes has its outcome journaled at once (a start compiles and
/// starts the run; it does not wait for it), so this bounds only a host
/// that cannot journal: the outcome, if any, is still in the journal later.
const OUTCOME_WAIT: Duration = Duration::from_secs(120);

/// Which entries of a conversation's journal a front reads.
#[derive(Debug, Clone, Default)]
pub struct JournalQuery {
    /// Only entries numbered after this.
    pub after: u64,
    /// Only entries of this thread.
    pub thread: Option<String>,
    /// Only entries of these kinds (`kind` as written); empty takes every
    /// kind, those of later releases too.
    pub kinds: Vec<String>,
    /// The most entries one page holds.
    pub limit: usize,
}

/// A page of a journal: the entries as written, the number of its last
/// entry (`head`, 0 when it has none), and whether more matching entries
/// follow the page.
#[derive(Debug, Clone, Serialize)]
pub struct JournalPage {
    pub entries: Vec<RawEntry>,
    pub head: u64,
    pub more: bool,
}

/// How the host took a loop command.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopDecision {
    Accepted,
    Refused,
}

/// A loop command's outcome, as its journal entry records it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoopOutcome {
    pub outcome: LoopDecision,
    /// Why it was refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The state the command left (accepted), or the state as it is
    /// (refused): what a command refused as stale should be made against.
    pub state: LoopState,
    /// What a command that answers with data says (`save`, `library`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// The outcome's journal entry.
    pub entry: EntryId,
}

/// The plan view of the revision a conversation's loop holds.
#[derive(Debug, Clone, Serialize)]
pub struct LoopView {
    pub revision_digest: String,
    pub view: sven_sdk::harness_plan::PlanView,
}

impl HostLink {
    /// A page of conversation `session`'s journal; an empty one when it
    /// has no journal yet.
    ///
    /// # Errors
    ///
    /// The journal cannot be read.
    pub async fn journal_page(
        &self,
        session: Uuid,
        query: JournalQuery,
    ) -> anyhow::Result<JournalPage> {
        let entries = self.raw_journal(session.to_string()).await?;
        let head = entries.last().map_or(0, |e| e.seq);
        let mut matching = entries.into_iter().filter(|e| {
            e.seq > query.after
                && query.thread.as_ref().is_none_or(|t| *t == e.thread)
                && (query.kinds.is_empty()
                    || e.body["kind"]
                        .as_str()
                        .is_some_and(|kind| query.kinds.iter().any(|k| k == kind)))
        });
        let entries: Vec<RawEntry> = matching.by_ref().take(query.limit).collect();
        let more = matching.next().is_some();
        Ok(JournalPage {
            entries,
            head,
            more,
        })
    }

    /// The entry `id` names, as written; `None` when there is none.
    ///
    /// # Errors
    ///
    /// The journal cannot be read.
    pub async fn journal_entry(&self, id: &EntryId) -> anyhow::Result<Option<RawEntry>> {
        let entries = self.raw_journal(id.conversation.clone()).await?;
        Ok(entries.into_iter().find(|e| e.seq == id.seq))
    }

    /// The plan view of the revision conversation `session`'s loop holds;
    /// `None` when it holds none.
    ///
    /// # Errors
    ///
    /// The revision does not compile to a view.
    pub fn loop_plan_view(&self, session: Uuid) -> anyhow::Result<Option<LoopView>> {
        let Some(revision) = self.loop_revisions.get(session) else {
            return Ok(None);
        };
        let view = sven_sdk::harness_plan_view(&revision.bundle)?;
        Ok(Some(LoopView {
            revision_digest: revision.digest.clone(),
            view,
        }))
    }

    /// Has the host carry out `command` as it would the server's, and
    /// answers its outcome.
    ///
    /// # Errors
    ///
    /// The host stopped, the journal cannot be read, or no outcome was
    /// journaled within [`OUTCOME_WAIT`].
    pub async fn loop_command(&self, command: LoopCommand) -> anyhow::Result<LoopOutcome> {
        let (session, request) = (command.session_id, command.request_id.clone());
        // Subscribed before anything is read, so no journal news is missed.
        let mut observed = self.observe();
        if let Some(outcome) = self.outcome_of(session, &request).await? {
            return Ok(outcome);
        }
        self.send(ControlCommand::LoopCommand(command)).await?;
        let waited = tokio::time::timeout(OUTCOME_WAIT, async {
            loop {
                match observed.recv().await {
                    Ok(Observed::Journal { session_id }) if session_id == session => {}
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => anyhow::bail!("the host has stopped"),
                }
                if let Some(outcome) = self.outcome_of(session, &request).await? {
                    return Ok(outcome);
                }
            }
        })
        .await;
        waited.unwrap_or_else(|_| {
            anyhow::bail!(
                "the host journaled no outcome of loop request {request} in time; \
                 read the journal for it later"
            )
        })
    }

    /// The outcome of loop request `request` in `session`'s journal.
    async fn outcome_of(
        &self,
        session: Uuid,
        request: &str,
    ) -> anyhow::Result<Option<LoopOutcome>> {
        let entries = self.raw_journal(session.to_string()).await?;
        Ok(entries.into_iter().find_map(|entry| {
            let (outcome, reason, state, result) = match entry.typed_body() {
                Body::CommandAccepted {
                    request_id,
                    command,
                    state,
                    result,
                } if request_id == request && command.starts_with("loop.") => {
                    (LoopDecision::Accepted, None, state, result)
                }
                Body::CommandRefused {
                    request_id,
                    command,
                    reason,
                    state,
                } if request_id == request && command.starts_with("loop.") => {
                    (LoopDecision::Refused, Some(reason), state, None)
                }
                _ => return None,
            };
            Some(LoopOutcome {
                outcome,
                reason,
                state: state.unwrap_or_default(),
                result,
                entry: EntryId {
                    conversation: entry.conversation,
                    seq: entry.seq,
                },
            })
        }))
    }

    /// Every entry of `conversation`'s journal, as written, read off the
    /// async workers.
    async fn raw_journal(&self, conversation: String) -> anyhow::Result<Vec<RawEntry>> {
        let root = self.journal_root.clone();
        Ok(
            tokio::task::spawn_blocking(move || sven_journal::read_raw(&root, &conversation))
                .await??,
        )
    }
}
