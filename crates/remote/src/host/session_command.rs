// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! What a server asks of one session: the commands its actor takes in the
//! order they arrive.

use sven_control::HistoryEntry;
use sven_tool_api::Permission;

use super::answers;
use super::commands::NoticeTurn;

pub(super) enum SessionCommand {
    Open {
        history: Vec<HistoryEntry>,
        /// The server took turns back: `history` replaces the conversation
        /// of a session already running, instead of being ignored.
        replace: bool,
        /// The language of the replies the server named
        /// (`new_session`'s `reply_language`); a session keeps the first
        /// it is given.
        reply_language: Option<String>,
    },
    Model(String),
    Input(answers::Input),
    /// The server tells the conversation something (`notify`).
    Notice(sven_vocab::Notice, NoticeTurn),
    /// Let go of the session to free what it holds: its record is saved and
    /// the actor ends; the next command for it starts it again from that
    /// record (`router::release_idle`). Sent only while no turn runs.
    Release,
    /// The server's answer to a tool call waiting for permission.
    Decide {
        call_id: String,
        answer: Permission,
    },
    /// Stop the answer named (`None`: the turn running, from a server that
    /// names none).
    Cancel(Option<String>),
    /// Stop one tool call of the running turn, by the model's id for it.
    CancelTool(String),
    /// The server asks how the session's goal stands.
    ReportGoal,
    /// Its conversation was archived or deleted: end it and forget it.
    Close,
    /// Facts the server decided, for the conversation's journal.
    JournalAppend(Vec<sven_journal::Fact>),
    /// A command for the conversation's loop.
    Loop(sven_control::loops::LoopCommand),
    /// The host restarted: resume the loop run it kept for this session.
    ResumeLoop,
}
