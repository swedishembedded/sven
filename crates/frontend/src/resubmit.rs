// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What the journal records when a surface edits the conversation and sends
//! it again (an edited message, a rerun, a message removed): the journal's
//! thread forks where the new messages stop continuing the old ones, and the
//! new thread starts with a `version_started` entry (ADR 0013) that names
//! the entry the new version replaces and why. A reader of the journal alone
//! sees that an edit happened, and what it replaced.

use std::io;

use sven_journal::{thread_entries, Body, Entry, EntryId, Journal, Role as Who, VersionCause};
use sven_model::{Message, Role};

/// Forks `journal`'s thread when `messages` (what the next turn will see,
/// before `text` is sent as the person's next message) does not continue
/// `history`, and records what the new version replaces. A fork that cannot
/// name the entry it replaces (the journal does not hold what the history
/// does) is still made, without the entry.
///
/// System messages are not conversation entries, and a message is compared by
/// its role and content alone.
///
/// # Errors
///
/// As [`Journal::fork`] and [`Journal::record`].
pub(crate) fn record_resubmit(
    journal: &Journal,
    history: &[Message],
    messages: &[Message],
    text: &str,
) -> io::Result<()> {
    let said = |m: &&Message| m.role != Role::System;
    let key = |m: &Message| serde_json::to_value((&m.role, &m.content)).ok();
    let before: Vec<&Message> = history.iter().filter(said).collect();
    let after: Vec<&Message> = messages.iter().filter(said).collect();
    let kept = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| key(a) == key(b))
        .count();
    if kept == before.len() {
        return Ok(());
    }
    // Read before the fork moves the journal to the new thread.
    let replaced = replaced_entry(journal, &before, kept, text);
    journal.fork(kept)?;
    if let Some((from_entry, cause)) = replaced {
        journal.record(Body::VersionStarted { from_entry, cause })?;
    }
    Ok(())
}

/// The entry the new version replaces from, and why: the person's message
/// that was edited (`edit`) or sent again as it was (`regenerate`), or, when
/// the history is cut after a person's message, the first entry of the answer
/// that is asked for again (`regenerate`). `before[kept]` is the first
/// message of the old version that the new one does not continue.
fn replaced_entry(
    journal: &Journal,
    before: &[&Message],
    kept: usize,
    text: &str,
) -> Option<(EntryId, VersionCause)> {
    let first = before.get(kept)?;
    let entries = journal.entries().ok()?;
    let read = thread_entries(&entries, &journal.thread());
    let is_person = |e: &&Entry| {
        matches!(
            e.body,
            Body::Message {
                role: Who::User,
                ..
            }
        )
    };
    let people: Vec<&Entry> = read.iter().copied().filter(is_person).collect();
    let turns = before[..kept]
        .iter()
        .filter(|m| m.role == Role::User)
        .count();
    if first.role == Role::User {
        let cause = if first.as_text() == Some(text) {
            VersionCause::Regenerate
        } else {
            VersionCause::Edit
        };
        return Some((people.get(turns)?.id(), cause));
    }
    let asked = people.get(turns.checked_sub(1)?)?;
    let answer = read
        .iter()
        .skip_while(|e| e.seq != asked.seq)
        .skip(1)
        .find(|e| answers(&e.body))?;
    Some((answer.id(), VersionCause::Regenerate))
}

/// Whether the entry is the model's (a reply or a call), not the person's.
fn answers(body: &Body) -> bool {
    match body {
        Body::Message { role, .. } => *role != Who::User,
        Body::ToolCall { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_journal::{read, Writer};

    const CONVERSATION: &str = "c1";

    /// A journal holding the conversation `turns`: each person's words, then
    /// the answer to it.
    fn journal_of(root: &std::path::Path, turns: &[(&str, &str)]) -> Journal {
        let journal = Journal::open(root, CONVERSATION, Writer::host("h1")).unwrap();
        for (asked, answer) in turns {
            journal.record(Body::message(Who::User, *asked)).unwrap();
            journal
                .record(Body::message(Who::Assistant, *answer))
                .unwrap();
        }
        journal
    }

    fn history(turns: &[(&str, &str)]) -> Vec<Message> {
        let mut history = vec![Message::system("be brief")];
        for (asked, answer) in turns {
            history.push(Message::user(*asked));
            history.push(Message::assistant(*answer));
        }
        history
    }

    fn versions(root: &std::path::Path) -> Vec<(String, EntryId, VersionCause)> {
        read(root, CONVERSATION)
            .unwrap()
            .into_iter()
            .filter_map(|e| match e.body {
                Body::VersionStarted { from_entry, cause } => Some((e.thread, from_entry, cause)),
                _ => None,
            })
            .collect()
    }

    fn id(seq: u64) -> EntryId {
        EntryId {
            conversation: CONVERSATION.into(),
            seq,
        }
    }

    const TURNS: [(&str, &str); 2] = [("one", "1"), ("two", "2")];

    #[test]
    fn an_edited_message_starts_an_edit_version_from_the_message_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "too").unwrap();
        let started = versions(dir.path());
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].1, id(3), "the second person's message");
        assert_eq!(started[0].2, VersionCause::Edit);
        assert_ne!(started[0].0, "main", "it is the first entry after the fork");
    }

    #[test]
    fn a_message_sent_again_as_it_was_is_a_regeneration() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "two").unwrap();
        let started = versions(dir.path());
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].1, id(3));
        assert_eq!(started[0].2, VersionCause::Regenerate);
    }

    #[test]
    fn a_history_cut_after_a_message_replaces_the_answer_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        // The answer to "two" is taken back; "two" stays.
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS)[..4], "").unwrap();
        let started = versions(dir.path());
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].1, id(4), "the answer's first entry");
        assert_eq!(started[0].2, VersionCause::Regenerate);
    }

    #[test]
    fn a_conversation_that_goes_on_is_not_forked_and_records_no_version() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        let mut longer = history(&TURNS);
        longer.push(Message::user("three"));
        record_resubmit(&journal, &history(&TURNS), &longer, "three").unwrap();
        assert!(versions(dir.path()).is_empty());
        assert_eq!(journal.thread(), "main");
    }

    #[test]
    fn a_history_the_journal_does_not_hold_forks_without_naming_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS[..1]);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "two").unwrap();
        assert!(versions(dir.path()).is_empty());
        assert_ne!(journal.thread(), "main");
    }
}
