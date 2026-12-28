// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for operating coding agents from
// anywhere while they work on the machine that has the code, for its
// clients. If your team needs expertise in remote agent control then you can
// procure our services by sending an email to info@swedishembedded.com.
//! Remote control of this machine's agent sessions through a server.
//!
//! * [`login`] - the one server this user signed in to, and its token
//!   (`sven auth login --server URL`).
//! * [`client`] - the HTTP binding of [`sven_control::remote`]: discovery,
//!   whoami, the command stream and event uploads.
//! * [`host`] - `sven rc`: one process that runs any number of sessions for
//!   the server, each an actor owning its own session controller.
//! * [`attach`] - `sven rc attach --tui`: a conversation the server keeps, as
//!   the agent session the full-screen UI shows.
//! * [`sandbox`] - `sven rc --hosted`: the kernel confines a hosted host to
//!   its own directory.
//! * [`presence`] - the presence of the person at the CLI or an editor,
//!   renewed with the server they signed in to.
//! * [`transcript`] - `sven rc show` and `sven rc attach`: a conversation the
//!   server keeps, synced as a replica of its shared document and read (and,
//!   attached, written to through the server) in the terminal.
//!
//! The server never reaches into the machine. The host connects out, takes
//! commands, and runs them through the same session controller every other
//! surface uses, under the same permission policy.

pub mod approvals;
pub mod attach;
pub mod attach_items;
pub mod client;
pub mod console;
pub mod container;
pub mod device;
pub mod export;
pub mod host;
pub mod journal_follow;
pub mod login;
pub mod presence;
pub mod printable;
pub mod process_tree;
pub mod rc_export;
pub mod recorder;
pub mod sandbox;
pub mod sessions;
pub mod start;
mod stop;
pub mod transcript;
mod usage;

pub use client::{
    admission_refusal, normalize_server, AdmissionRefusal, Busy, ConversationNotFound,
    ConversationsUnavailable, Disconnected, EnvironmentTaken, RemoteClient, ServerRefused,
    TokenRefused, UnreadableCommand,
};
pub use console::WAITING_LINE;
pub use host::loop_control::{JournalPage, JournalQuery, LoopDecision, LoopOutcome, LoopView};
pub use host::{
    restrict_to_hosted, run_host, EnvironmentTools, HostIdentity, HostLink, HostOptions, Observed,
    ShareReach, HOSTED_TOOLS,
};
pub use login::RemoteLogin;
pub use sessions::SessionStore;
