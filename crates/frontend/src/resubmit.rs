// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What the journal records when a surface edits the conversation and sends
//! it again (an edited message, a rerun, a message removed): a
//! `version_started` entry (ADR 0013) on the conversation's own thread names
//! the entry the new version replaces and why, and the turn goes on from
//! there on the same thread. The interaction model folds that entry, so every
//! surface that follows the conversation sees the new version; a reader of
//! the journal alone sees that an edit happened, and what it replaced.

use std::io;

use sven_journal::{shown_entries, Body, Entry, EntryId, Journal, Role as Who, VersionCause};
use sven_model::{Message, Role};

/// Records on `journal`'s thread, when `messages` (what the next turn will
/// see, before `text` is sent as the person's next message) does not continue
/// `history`, which entry the new version replaces and why. The thread is not
/// forked. When the journal does not hold what the history does, no entry can
/// be named and nothing is recorded.
///
/// System messages are not conversation entries, and a message is compared by
/// its role and content alone.
///
/// # Errors
///
/// As [`Journal::record`].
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
    if let Some((from_entry, cause)) = replaced_entry(journal, &before, kept, text) {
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
    let read = shown_entries(&entries, &journal.thread());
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
        assert_eq!(started[0].0, "main", "the thread is not forked");
        assert_eq!(journal.thread(), "main");
        assert!(!forked(dir.path()));
    }

    #[test]
    fn the_model_of_the_main_thread_shows_the_new_version_after_an_edit() {
        use sven_interaction::{Model, Source};
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "too").unwrap();
        journal.record(Body::message(Who::User, "too")).unwrap();
        journal.record(Body::message(Who::Assistant, "2b")).unwrap();
        let entries = read(dir.path(), CONVERSATION).unwrap();
        let mut model = Model::main(Source::Record);
        model.apply_entries(&entries);
        assert_eq!(
            model.snapshot().messages.len(),
            4,
            "one, 1, too, 2b: the replaced pair is out"
        );
        assert_eq!(restored(dir.path()), ["one", "1", "too", "2b"]);
    }

    /// The text of the messages `chat` rebuilds from the journal.
    fn restored(root: &std::path::Path) -> Vec<String> {
        let entries = read(root, CONVERSATION).unwrap();
        sven_journal::chat(&entries, "main")
            .into_iter()
            .filter_map(|item| match item {
                sven_journal::ChatItem::Message {
                    content: sven_journal::Content::Inline { text },
                    ..
                } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_restored_history_after_two_edits_holds_the_latest_version_only() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "too").unwrap();
        journal.record(Body::message(Who::User, "too")).unwrap();
        journal.record(Body::message(Who::Assistant, "2b")).unwrap();
        let edited = [TURNS[0], ("too", "2b")];
        record_resubmit(&journal, &history(&edited), &history(&edited[..1]), "tre").unwrap();
        journal.record(Body::message(Who::User, "tre")).unwrap();
        journal.record(Body::message(Who::Assistant, "2c")).unwrap();
        assert_eq!(restored(dir.path()), ["one", "1", "tre", "2c"]);
        assert_eq!(
            versions(dir.path()).len(),
            2,
            "the second names the first's message"
        );
    }

    fn forked(root: &std::path::Path) -> bool {
        read(root, CONVERSATION)
            .unwrap()
            .iter()
            .any(|e| matches!(e.body, Body::ThreadForked { .. }))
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
    fn a_history_the_journal_does_not_hold_records_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_of(dir.path(), &TURNS[..1]);
        record_resubmit(&journal, &history(&TURNS), &history(&TURNS[..1]), "two").unwrap();
        assert!(versions(dir.path()).is_empty());
        assert!(!forked(dir.path()));
        assert_eq!(journal.thread(), "main");
    }
}
