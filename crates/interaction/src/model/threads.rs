// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in showing the work of separate
// agents beside a conversation then you can procure our services by sending
// an email to info@swedishembedded.com.
//! The nested threads of a conversation as the model knows them
//! (SL-SPEC-014 NST-2, NST-5): one card each, made from the `thread_opened`
//! entry that opens a thread and from what is written after it, on the
//! thread and on the thread it was opened from.
//!
//! A thread's state is not an entry: a step's thread is done when its attempt
//! ended, a subagent's when its parent has the result of the call that
//! started it, and either is failed when the run or an error flag says so.

use sven_journal::{AttemptOutcome, Body, Entry, Role, ThreadWhat};

use super::{shown, Model};
use crate::snapshot::{NestedThread, ThreadState};

/// The longest last line a card holds.
const LAST_LINE_CHARS: usize = 200;

impl Model {
    /// Takes note of `entry`, of any thread, for the nested threads. Each
    /// entry counts once, by its number.
    pub(super) fn track_threads(&mut self, entry: &Entry) {
        if entry.seq <= self.threads_seq {
            return;
        }
        self.threads_seq = entry.seq;
        self.note_thread_entry(&entry.thread, &entry.body, Some(entry.at_ms));
    }

    /// Takes note of `body`, written on `thread` at `at_ms` when known.
    pub(super) fn note_thread_entry(&mut self, thread: &str, body: &Body, at_ms: Option<u64>) {
        let shown_thread = self.snapshot.thread.clone();
        match body {
            Body::ThreadOpened {
                thread: opened,
                parent,
                what,
                opened_by,
                run,
                step,
                item,
                attempt,
                call,
            } if opened != &shown_thread
                && !self.snapshot.threads.iter().any(|t| &t.thread == opened) =>
            {
                self.snapshot.threads.push(NestedThread {
                    thread: opened.clone(),
                    parent: parent.clone(),
                    what: *what,
                    title: opened_by.clone(),
                    run: run.clone(),
                    step: step.clone(),
                    item: item.clone(),
                    attempt: *attempt,
                    call: call.clone(),
                    after_message: (parent == &shown_thread)
                        .then_some(self.snapshot.messages.len()),
                    state: ThreadState::Running,
                    tool_calls: 0,
                    opened_at_ms: at_ms,
                    last_at_ms: at_ms,
                    last_line: None,
                });
            }
            Body::StepStarted {
                run, step, item, ..
            } => self.set_step_threads(run, step, item.as_deref(), ThreadState::Running),
            Body::AttemptEnded {
                run,
                step,
                item,
                outcome,
                ..
            } => {
                let state = match outcome {
                    AttemptOutcome::Completed | AttemptOutcome::Skipped => Some(ThreadState::Done),
                    AttemptOutcome::Failed => Some(ThreadState::Failed),
                    AttemptOutcome::Retried | AttemptOutcome::Unknown => None,
                };
                if let Some(state) = state {
                    self.set_step_threads(run, step, item.as_deref(), state);
                }
            }
            Body::ToolResult { call_id, .. } => {
                for nested in self.snapshot.threads.iter_mut().filter(|t| {
                    t.what == ThreadWhat::Agent
                        && t.parent == thread
                        && t.call.as_deref() == Some(call_id)
                        && t.state == ThreadState::Running
                }) {
                    nested.state = ThreadState::Done;
                }
            }
            _ => {}
        }
        // What is written on a nested thread is on its card.
        let Some(nested) = self
            .snapshot
            .threads
            .iter_mut()
            .find(|t| t.thread == thread)
        else {
            return;
        };
        if at_ms.is_some() {
            nested.last_at_ms = at_ms;
        }
        match body {
            Body::ToolCall { .. } => nested.tool_calls += 1,
            Body::Message {
                role: Role::Assistant,
                content,
                ..
            } => {
                if let Some(line) = last_line(&shown(content)) {
                    nested.last_line = Some(line);
                }
            }
            Body::DiagnosticFlag {
                flag: sven_journal::DiagnosticKind::Error,
                ..
            } => nested.state = ThreadState::Failed,
            _ => {}
        }
    }

    fn set_step_threads(&mut self, run: &str, step: &str, item: Option<&str>, state: ThreadState) {
        for nested in self.snapshot.threads.iter_mut().filter(|t| {
            t.what == ThreadWhat::Step
                && t.run.as_deref() == Some(run)
                && t.step.as_deref() == Some(step)
                && t.item.as_deref() == item
        }) {
            nested.state = state;
        }
    }
}

/// The last line of `text` that says something, cut to what a card holds.
fn last_line(text: &str) -> Option<String> {
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(LAST_LINE_CHARS).collect())
}
