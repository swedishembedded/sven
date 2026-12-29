// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent hosts and servers that
// are released on their own schedules and still agree on what each can do,
// for its clients. If your team needs expertise in negotiated protocol
// features then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a host says it can do when it attaches to its server: the
//! `x-sven-capabilities` header, the capabilities every host has, and the
//! ones its owner chooses to offer.

/// The header a host sends when it attaches to an environment, naming what
/// it can do (comma-separated): `ask-every-tool`, it honours
/// [`ControlCommand::SendInput`](crate::ControlCommand::SendInput)'s `ask_every_tool`; `cancel-tool`, it stops
/// one tool call on [`ControlCommand::CancelTool`](crate::ControlCommand::CancelTool) (a server offers that only
/// for a host that says so); `replace-history`, it replaces the conversation
/// (and drops the goal) it kept for a session on
/// [`ControlCommand::NewSession`](crate::ControlCommand::NewSession)'s `replace_history`, and names its answers;
/// `steer`, it hands [`ControlCommand::SendInput`](crate::ControlCommand::SendInput)'s `steer` to the running
/// turn at its next safe point, ends the answer it was writing there and
/// continues as the steering input's answer (a server sends a steering input
/// only to a host that says so); `goal-unlimited`, it takes a goal with no
/// turn limit (`/goal --turns unlimited`, `GoalCommand::Set`'s
/// `"max_turns": "unlimited"`) and reports it as `max_turns: null`, which a
/// host without it refuses or cannot read; `workspace-read`, it answers
/// [`ControlCommand::ReadWorkspace`](crate::ControlCommand::ReadWorkspace); `usage-report` (only a host on a person's
/// own computer, never a hosted or `--login-file` one), it posts the machine's
/// load to [`remote::USAGE_ENDPOINT`](crate::remote::USAGE_ENDPOINT) as a [`remote::UsageReport`](crate::remote::UsageReport); `terminal`
/// (only a host started with `sven rc --terminal` or a hosted one), it runs the terminals of
/// [`ControlCommand::TerminalOpen`](crate::ControlCommand::TerminalOpen); `preview` (only a host started with
/// `sven rc --preview` or a hosted one), it makes the requests of
/// [`ControlCommand::ProxyHttp`](crate::ControlCommand::ProxyHttp);
/// `presence` (only a host on a person's own computer), the interactive CLI
/// and editor of this sven on that computer report their person's presence
/// themselves ([`crate::presence`]), so the server stops counting the
/// computer as a client it cannot see; `limits`, it keeps the limits of
/// [`ControlCommand::SetLimits`](crate::ControlCommand::SetLimits) ([`crate::limits`]); `journal`
/// ([`JOURNAL_CAPABILITY`]); `journal-facts` ([`JOURNAL_FACTS_CAPABILITY`]); `journal-versions` ([`JOURNAL_VERSIONS_CAPABILITY`]); `loops`, it takes
/// [`ControlCommand::LoopCommand`](crate::ControlCommand::LoopCommand) ([`crate::loops`]);
/// `conversation-loops` ([`crate::loops::CONVERSATION_LOOPS_CAPABILITY`]), it
/// holds a loop in the conversation and takes `open`, `start` of the held plan,
/// `fill`, `rerun`, `keep_stale`, `stop_step`, `close`, `save` and `library`; `loop-retry` ([`crate::loops::LOOP_RETRY_CAPABILITY`]),
/// it takes `retry` of a step attempt; `artifact-versions`, the files its loop runs publish are declared with
/// their `path` and producing step and kept as versions the server numbers
/// after verifying them, and its runs' artifact inputs are fetched by
/// version id ([`remote::conversation_artifact_endpoint`](crate::remote::conversation_artifact_endpoint)); `catalog`, `invoke`
/// and `inbox`, the catalog, typed invocations and the inbox of
/// [`crate::catalog`] (SL-SPEC-011); `reply-language`
/// ([`crate::REPLY_LANGUAGE_CAPABILITY`]), it takes
/// [`ControlCommand::NewSession`](crate::ControlCommand::NewSession)'s `reply_language`.
pub const HOST_CAPABILITIES_HEADER: &str = "x-sven-capabilities";
/// The capabilities every host has, as [`HOST_CAPABILITIES_HEADER`] names them.
pub const HOST_CAPABILITIES: &str =
    "artifact-versions,ask-every-tool,cancel-tool,catalog,conversation-loops,goal-unlimited,inbox,invoke,journal,journal-facts,journal-versions,limits,loop-retry,loops,peer-notice,replace-history,reply-language,steer,stream-identity,workspace-read";
/// What a host that runs terminals adds to [`HOST_CAPABILITIES`].
pub const TERMINAL_CAPABILITY: &str = "terminal";
/// What a host that relays loopback web requests adds to [`HOST_CAPABILITIES`].
pub const PREVIEW_CAPABILITY: &str = "preview";
/// What a host that reports its machine's load adds to [`HOST_CAPABILITIES`].
pub const USAGE_CAPABILITY: &str = "usage-report";
/// What a host that sends a conversation's diagnostic report to its server
/// adds to [`HOST_CAPABILITIES`]: it reads and writes
/// [`remote::conversation_diagnostic_report_endpoint`](crate::remote::conversation_diagnostic_report_endpoint)
/// (`docs/guides/diagnostics.md`).
pub const DIAGNOSTICS_CAPABILITY: &str = "diagnostics";

/// Among [`HOST_CAPABILITIES`]: the host numbers its conversations' journals
/// (`sven-journal`) and keeps them with the server at
/// [`remote::JOURNAL_ENDPOINT`](crate::remote::JOURNAL_ENDPOINT), and takes
/// [`ControlCommand::JournalAppend`](crate::ControlCommand::JournalAppend). A
/// server reads journal batches only from a host that says so.
pub const JOURNAL_CAPABILITY: &str = "journal";

/// Among [`HOST_CAPABILITIES`]: the host keeps what a server adds to a
/// person's message and to the journal around it (ADR 0014): the `by`,
/// `files` and `mentions` of a `message`, and the kinds `approval_details`
/// and `conversation_moved`, which it takes when a server appends them
/// ([`ControlCommand::JournalAppend`](crate::ControlCommand::JournalAppend)).
/// A server appends them only to a host that says so; a reader that does not
/// know them skips them.
pub const JOURNAL_FACTS_CAPABILITY: &str = "journal-facts";

/// Among [`HOST_CAPABILITIES`]: the host writes the journal entries that
/// record editing, rerun, retry and removal (`version_started` and
/// `entries_withdrawn`, ADR 0013) and takes them when a server appends them
/// ([`ControlCommand::JournalAppend`](crate::ControlCommand::JournalAppend)).
/// A server appends them only to a host that says so; a reader that does not
/// know them skips them.
pub const JOURNAL_VERSIONS_CAPABILITY: &str = "journal-versions";

/// Among [`HOST_CAPABILITIES`]: every session event of an answer the host
/// sends names its reply (`part`) and, for a text or reasoning delta, its
/// `offset` ([`ControlEvent::Session`](crate::ControlEvent::Session)), so a
/// client places each word exactly, ignores a duplicate and sees a gap (ADR
/// 0011).
pub const STREAM_IDENTITY_CAPABILITY: &str = "stream-identity";

/// What a host chooses to offer on top of [`HOST_CAPABILITIES`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostOffers {
    /// Shells for the server ([`TERMINAL_CAPABILITY`]).
    pub terminal: bool,
    /// Requests to the host's loopback web servers ([`PREVIEW_CAPABILITY`]).
    pub preview: bool,
    /// Reports of the machine's load ([`USAGE_CAPABILITY`]).
    pub usage: bool,
    /// Its interactive clients report presence
    /// ([`crate::presence::PRESENCE_CAPABILITY`]).
    pub presence: bool,
    /// Diagnostic reports of its conversations ([`DIAGNOSTICS_CAPABILITY`]).
    pub diagnostics: bool,
    /// Its sessions run no loops (a hosted host): it leaves out
    /// [`crate::loops::LOOPS_CAPABILITY`],
    /// [`crate::loops::CONVERSATION_LOOPS_CAPABILITY`] and `loop-retry`.
    pub without_loops: bool,
}

/// The capabilities among [`HOST_CAPABILITIES`] that a host whose sessions
/// run no loops leaves out ([`HostOffers::without_loops`]).
pub const LOOP_CAPABILITIES: [&str; 3] = [
    crate::loops::CONVERSATION_LOOPS_CAPABILITY,
    "loop-retry",
    crate::loops::LOOPS_CAPABILITY,
];

/// The value of [`HOST_CAPABILITIES_HEADER`] for a host, alphabetical.
pub fn host_capabilities(offers: HostOffers) -> String {
    let mut all: Vec<&str> = HOST_CAPABILITIES
        .split(',')
        .filter(|c| !(offers.without_loops && LOOP_CAPABILITIES.contains(c)))
        .collect();
    if offers.terminal {
        all.push(TERMINAL_CAPABILITY);
    }
    if offers.preview {
        all.push(PREVIEW_CAPABILITY);
    }
    if offers.usage {
        all.push(USAGE_CAPABILITY);
    }
    if offers.diagnostics {
        all.push(DIAGNOSTICS_CAPABILITY);
    }
    if offers.presence {
        all.push(crate::presence::PRESENCE_CAPABILITY);
    }
    all.sort_unstable();
    all.join(",")
}
