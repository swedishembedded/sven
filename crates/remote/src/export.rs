// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for getting every agent
// conversation out of a server for offline data processing for its clients.
// If your team needs expertise in agent conversation records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! `sven export DIR --server`: every conversation the person keeps on the
//! server `sven auth login` signed in to, as one ATIF trajectory each,
//! made from its journal by the converter the browser runs too
//! ([`sven_trajectory::journal::trajectory`]), so a conversation exported
//! here and copied from a page give the same steps.
//!
//! Stored payloads the entries name are read too, so the trajectory holds
//! the full text. A conversation that cannot be read is reported and the
//! others are still exported; a file an earlier export wrote is replaced.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use anyhow::{bail, Context as _};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sven_control::remote::PersonConversation;
use sven_journal::{Content, Entry, MAIN_THREAD};
use sven_session_store::{ChatStatus, ExportSummary, SvenSessionMeta};

use crate::RemoteClient;

/// Export every conversation of the person on the server into `dest` as
/// `<id>.json`.
///
/// # Errors
///
/// `dest` cannot be made, or the list of conversations cannot be read; a
/// conversation that fails on its own is in the summary's `failed`.
pub async fn export_server(client: &RemoteClient, dest: &Path) -> anyhow::Result<ExportSummary> {
    fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut summary = ExportSummary::default();
    let mut cursor: Option<String> = None;
    loop {
        let page = client.person_conversations(cursor.as_deref()).await?;
        for conversation in &page.conversations {
            let id = conversation.id.to_string();
            match export_one(client, conversation, dest).await {
                Ok(()) => summary.exported.push(id),
                Err(e) => summary.failed.push((id, format!("{e:#}"))),
            }
        }
        match page.next_cursor {
            Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
            Some(_) => bail!("the server gave the same cursor twice"),
            None => break,
        }
    }
    summary.exported.sort();
    summary.failed.sort();
    Ok(summary)
}

async fn export_one(
    client: &RemoteClient,
    conversation: &PersonConversation,
    dest: &Path,
) -> anyhow::Result<()> {
    let entries = read_journal(client, conversation).await?;
    let mut payloads = HashMap::new();
    for digest in stored_digests(&entries) {
        if let Some(bytes) = client.person_payload(conversation.id, &digest).await? {
            if let Ok(text) = String::from_utf8(bytes) {
                payloads.insert(digest, text);
            }
        }
    }
    let read = |content: &Content| match content {
        Content::Stored { digest, .. } => payloads.get(digest).cloned(),
        _ => None,
    };
    let mut trajectory = sven_trajectory::journal::trajectory(&entries, MAIN_THREAD, &read);
    trajectory.session_id = Some(conversation.id.to_string());
    meta_of(conversation).apply_to_trajectory(&mut trajectory);
    atif::persist::write_trajectory(&dest.join(format!("{}.json", conversation.id)), &trajectory)?;
    Ok(())
}

/// Every entry the server holds, page by page, each page after the last
/// number of the one before.
async fn read_journal(
    client: &RemoteClient,
    conversation: &PersonConversation,
) -> anyhow::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut after = 0;
    loop {
        let page = client.person_journal(conversation.id, after).await?;
        let Some(last) = page.entries.last().map(|e| e.seq) else {
            break;
        };
        if last <= after {
            bail!("the server answered entries at or before {after} when asked for those after it");
        }
        for raw in page.entries {
            entries.push(serde_json::from_value(serde_json::to_value(raw)?)?);
        }
        after = last;
        if after >= page.head {
            break;
        }
    }
    Ok(entries)
}

/// The digests of the stored payloads anywhere in `entries`' bodies.
fn stored_digests(entries: &[Entry]) -> BTreeSet<String> {
    fn walk(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if map.get("form").and_then(Value::as_str) == Some("stored") {
                    if let Some(digest) = map.get("digest").and_then(Value::as_str) {
                        found.insert(digest.to_string());
                    }
                }
                map.values().for_each(|v| walk(v, found));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    for entry in entries {
        if let Ok(body) = serde_json::to_value(&entry.body) {
            walk(&body, &mut found);
        }
    }
    found
}

/// The metadata a local session carries, from what the server says.
fn meta_of(conversation: &PersonConversation) -> SvenSessionMeta {
    let mut meta = SvenSessionMeta::new(conversation.title.clone());
    let time = |text: &str| {
        DateTime::parse_from_rfc3339(text)
            .map(|t| t.with_timezone(&Utc))
            .ok()
    };
    if let Some(created) = time(&conversation.created_at) {
        meta.created_at = created;
    }
    if let Some(updated) = time(&conversation.updated_at) {
        meta.updated_at = updated;
    }
    meta.origin.clone_from(&conversation.origin);
    meta.labels.clone_from(&conversation.labels);
    if conversation.state == "archived" {
        meta.status = ChatStatus::Archived;
    }
    meta
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
