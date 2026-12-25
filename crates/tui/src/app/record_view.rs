// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements auditable agent systems for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The activity view (SL-SPEC-004 TUI-25), for power users: the active
//! conversation's journal entries with their ids, kinds, answers and
//! writers, then the live frames the terminal received since it opened,
//! shown in the viewer, where they can be searched and copied.

use std::collections::VecDeque;

use sven_journal::Entry;

use super::App;

/// How many live frames the terminal keeps for the view, the latest.
pub(crate) const FRAMES_KEPT: usize = 200;

/// The longest a frame's description is shown.
const FRAME_CHARS: usize = 160;

/// The live frames received, each with its number, the latest last.
#[derive(Debug, Default)]
pub(crate) struct RecentFrames {
    next: u64,
    frames: VecDeque<(u64, String)>,
}

impl RecentFrames {
    /// Keeps a description of `event`, dropping the oldest past the bound.
    pub(crate) fn push(&mut self, event: &impl std::fmt::Debug) {
        self.next += 1;
        let mut text = format!("{event:?}");
        if let Some((cut, _)) = text.char_indices().nth(FRAME_CHARS) {
            text.truncate(cut);
            text.push('…');
        }
        self.frames.push_back((self.next, text));
        while self.frames.len() > FRAMES_KEPT {
            self.frames.pop_front();
        }
    }
}

/// One entry as a line: its id, kind, answer and writer.
fn entry_line(e: &Entry) -> String {
    let answer = e
        .answer_id
        .as_deref()
        .map_or(String::new(), |a| format!("  answer {a}"));
    let writer = serde_json::to_value(e.writer.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    format!(
        "{}  {}{answer}  by {writer} {}",
        e.id(),
        e.body.kind(),
        e.writer.id
    )
}

/// The view's text: the entries, then the frames.
pub(crate) fn record_text(entries: Result<Vec<Entry>, String>, frames: &RecentFrames) -> String {
    let mut out = String::from("JOURNAL ENTRIES\n");
    match entries {
        Ok(entries) if entries.is_empty() => out.push_str("  none yet\n"),
        Ok(entries) => {
            for e in &entries {
                out.push_str(&entry_line(e));
                out.push('\n');
            }
        }
        Err(why) => out.push_str(&format!("  {why}\n")),
    }
    out.push_str(&format!(
        "\nLIVE FRAMES (the latest {FRAMES_KEPT} this terminal received)\n"
    ));
    if frames.frames.is_empty() {
        out.push_str("  none yet\n");
    }
    for (n, text) in &frames.frames {
        out.push_str(&format!("frame {n}  {text}\n"));
    }
    out
}

impl App {
    /// Opens the activity view of the active conversation in the viewer.
    pub(crate) fn open_record(&mut self) {
        let entries = match &self.launch.journal_root {
            Some(root) => sven_journal::read(root, self.sessions.active_id.as_str())
                .map_err(|e| format!("the journal cannot be read: {e}")),
            None => Err("this session keeps no journal".to_string()),
        };
        let text = record_text(entries, &self.recent_frames);
        self.show_notice(&text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TUI-25: the view lists each entry by its id and kind, then the
    /// frames, keeping only the latest of them.
    #[test]
    fn the_view_lists_entries_by_id_then_the_latest_frames() {
        let entry = Entry {
            conversation: "c1".into(),
            thread: sven_journal::MAIN_THREAD.into(),
            seq: 3,
            writer: sven_journal::Writer::host("h1"),
            at_ms: 0,
            answer_id: Some("a1".into()),
            body: sven_journal::Body::message(sven_journal::Role::User, "hi"),
        };
        let mut frames = RecentFrames::default();
        for i in 0..FRAMES_KEPT + 5 {
            frames.push(&i);
        }
        let text = record_text(Ok(vec![entry.clone()]), &frames);
        assert!(
            text.contains(&format!("{}  message  answer a1  by host h1", entry.id())),
            "{text}"
        );
        assert!(
            !text.contains("frame 5  4\n"),
            "the oldest frames are dropped"
        );
        assert!(text.contains(&format!("frame {}  {}", FRAMES_KEPT + 5, FRAMES_KEPT + 4)));
        let none = record_text(
            Err("this session keeps no journal".into()),
            &RecentFrames::default(),
        );
        assert!(none.contains("this session keeps no journal"));
    }
}
