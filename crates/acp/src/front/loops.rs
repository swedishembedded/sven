// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering and watching
// long-running agent workflows from the editor, for its clients. If your team
// needs expertise in editor integration of agent runs then you can procure
// our services by sending an email to info@swedishembedded.com.
//! A conversation's loop and journal through the host front (SL-SPEC-002
//! PRO-5), carried out by the host as the server's loop commands are
//! (`sven_remote::HostLink::loop_command`):
//!
//! * [`LOOP_COMMAND_METHOD`] `{session_id, request_id, against, action, ...}`
//!   (exactly `loop_command` without its `type`) answers `{outcome:
//!   "accepted"|"refused", reason?, state, entry}`.
//! * [`LOOP_PLAN_VIEW_METHOD`] `{sessionId}` answers `{revisionDigest, view}`
//!   (`view` a `sven-plan-view/1`), both `null` when the loop holds no
//!   revision.
//! * [`JOURNAL_READ_METHOD`] `{sessionId, after?, thread?, kinds?, limit?}`
//!   answers `{entries, head, more}`, the entries as written.
//! * [`JOURNAL_ENTRY_METHOD`] `{id}` (`<conversation>#<seq>`) answers
//!   `{entry}` (`null` when there is none).
//! * [`JOURNAL_APPENDED_METHOD`] (notification) `{sessionId, entries}`: once
//!   a client has read a conversation's journal, each entry numbered after
//!   the `head` it read, once and in order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use agent_client_protocol::{Error, Result as AcpResult};
use serde::Deserialize;
use serde_json::{json, Value};
use sven_remote::{HostLink, JournalQuery};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::agent::Shared;
use super::{ext, ToClient};

/// Request: a loop command.
pub const LOOP_COMMAND_METHOD: &str = "sven/loop/command";
/// Request: the plan view of the revision a conversation's loop holds.
pub const LOOP_PLAN_VIEW_METHOD: &str = "sven/loop/plan_view";
/// Request: a page of a conversation's journal.
pub const JOURNAL_READ_METHOD: &str = "sven/journal/read";
/// Request: one journal entry by its id.
pub const JOURNAL_ENTRY_METHOD: &str = "sven/journal/entry";
/// Notification: entries a followed journal gained.
pub const JOURNAL_APPENDED_METHOD: &str = "sven/journal/appended";

/// The most entries a page or a notification holds unless a read asks
/// for fewer.
const PAGE: usize = 500;
/// The longest request id a command may carry.
const REQUEST_ID_MAX: usize = 200;

/// What the journal follower of one client is told.
pub(crate) enum Follow {
    /// The client read `session`'s journal up to `head`: from then on it is
    /// told what comes after (a later read does not move it).
    From { session: Uuid, head: u64 },
    /// `session`'s journal gained entries.
    Due(Uuid),
    /// The client may have missed news: every followed journal is read.
    All,
}

/// Answers `method` if it is one of this module's, `None` otherwise.
pub(crate) async fn handle(
    method: &str,
    params: &str,
    host: &HostLink,
    shared: &Rc<RefCell<Shared>>,
) -> Option<AcpResult<Value>> {
    Some(match method {
        LOOP_COMMAND_METHOD => loop_command(params, host).await,
        LOOP_PLAN_VIEW_METHOD => plan_view(params, host),
        JOURNAL_READ_METHOD => journal_read(params, host, shared).await,
        JOURNAL_ENTRY_METHOD => journal_entry(params, host).await,
        _ => return None,
    })
}

fn parsed<'a, T: Deserialize<'a>>(params: &'a str) -> AcpResult<T> {
    serde_json::from_str(params).map_err(|e| Error::invalid_params().data(e.to_string()))
}

fn answer(value: impl serde::Serialize) -> AcpResult<Value> {
    serde_json::to_value(value).map_err(|e| Error::internal_error().data(e.to_string()))
}

fn failed(error: &anyhow::Error) -> Error {
    super::refusal::error_of(error)
}

async fn loop_command(params: &str, host: &HostLink) -> AcpResult<Value> {
    let command: sven_control::loops::LoopCommand = parsed(params)?;
    let request = command.request_id.trim();
    if request.is_empty() || command.request_id.len() > REQUEST_ID_MAX {
        return Err(Error::invalid_params().data(format!(
            "a request id of 1 to {REQUEST_ID_MAX} bytes, not blank"
        )));
    }
    answer(host.loop_command(command).await.map_err(|e| failed(&e))?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionParams {
    session_id: Uuid,
}

fn plan_view(params: &str, host: &HostLink) -> AcpResult<Value> {
    let params: SessionParams = parsed(params)?;
    match host.loop_plan_view(params.session_id) {
        Ok(Some(view)) => Ok(json!({"revisionDigest": view.revision_digest, "view": view.view})),
        Ok(None) => Ok(json!({"revisionDigest": null, "view": null})),
        Err(e) => Err(failed(&e)),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadParams {
    session_id: Uuid,
    #[serde(default)]
    after: u64,
    thread: Option<String>,
    #[serde(default)]
    kinds: Vec<String>,
    limit: Option<usize>,
}

async fn journal_read(
    params: &str,
    host: &HostLink,
    shared: &Rc<RefCell<Shared>>,
) -> AcpResult<Value> {
    let params: ReadParams = parsed(params)?;
    let query = JournalQuery {
        after: params.after,
        thread: params.thread,
        kinds: params.kinds,
        limit: params.limit.unwrap_or(PAGE).clamp(1, PAGE),
    };
    let page = host
        .journal_page(params.session_id, query)
        .await
        .map_err(|e| failed(&e))?;
    if let Some(follow) = &shared.borrow().follow {
        let _ = follow.send(Follow::From {
            session: params.session_id,
            head: page.head,
        });
    }
    answer(page)
}

async fn journal_entry(params: &str, host: &HostLink) -> AcpResult<Value> {
    #[derive(Deserialize)]
    struct Params {
        id: String,
    }
    let params: Params = parsed(params)?;
    let id: sven_journal::EntryId = params
        .id
        .parse()
        .map_err(|e: sven_journal::EntryIdError| Error::invalid_params().data(e.to_string()))?;
    let entry = host.journal_entry(&id).await.map_err(|e| failed(&e))?;
    Ok(json!({ "entry": entry }))
}

/// Tells the client, for each journal it follows, every entry after the
/// last it was told or read, in order and once. One task per client, so its
/// reads and notifications never overlap.
pub(crate) fn follow_journals(
    link: HostLink,
    mut follows: mpsc::UnboundedReceiver<Follow>,
    to_client: mpsc::UnboundedSender<ToClient>,
) {
    tokio::task::spawn_local(async move {
        let mut told: HashMap<Uuid, u64> = HashMap::new();
        while let Some(follow) = follows.recv().await {
            let due: Vec<Uuid> = match follow {
                Follow::From { session, head } => {
                    told.entry(session).or_insert(head);
                    vec![session]
                }
                Follow::Due(session) if told.contains_key(&session) => vec![session],
                Follow::Due(_) => continue,
                Follow::All => told.keys().copied().collect(),
            };
            for session in due {
                tell_new(&link, session, &mut told, &to_client).await;
            }
        }
    });
}

async fn tell_new(
    link: &HostLink,
    session: Uuid,
    told: &mut HashMap<Uuid, u64>,
    to_client: &mpsc::UnboundedSender<ToClient>,
) {
    loop {
        let after = told.get(&session).copied().unwrap_or_default();
        let query = JournalQuery {
            after,
            limit: PAGE,
            ..JournalQuery::default()
        };
        let page = match link.journal_page(session, query).await {
            Ok(page) => page,
            Err(e) => {
                tracing::warn!("conversation {session}: its journal could not be read: {e:#}");
                return;
            }
        };
        let Some(last) = page.entries.last().map(|e| e.seq) else {
            return;
        };
        told.insert(session, last);
        let note = json!({"sessionId": session, "entries": page.entries});
        let _ = to_client.send(ToClient::Ext(ext(JOURNAL_APPENDED_METHOD, &note)));
        if !page.more {
            return;
        }
    }
}
