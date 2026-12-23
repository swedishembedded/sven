// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Capacity verification of sven's clients (SE-CAP-001, work package H): the
//! entry point launches N sven instances against a remote-control server,
//! holds them for a duration and reports what each did as one JSON document
//! ([`Report`]). It drives the `sven` binary and measures each instance's
//! process tree from outside with sven's own measurement
//! ([`sven_remote::process_tree`]); it never loads a server of the company's
//! ([`guard`]).
//!
//! The workload profiles (SE-CAP-001 appendix C, `capacity/profiles` of the
//! bench repository) map to instances as follows:
//!
//! | profile | operation | an instance is |
//! |---------|-----------|----------------|
//! | WK-003 | `sven_turn` | a `sven rc --login-file` host, connected, and a closed loop of headless mock-model turns beside it, each in a fresh copy of the bench task's workspace |
//! | WK-004 | `hosted_agent_resident` | a `sven rc --hosted --sandbox DIR` host of its own, resident |
//! | WK-005 | `hosted_agent_turn` | such a host answering messages the server sends it; see [`HostedTurns`] |
//! | WK-007 | `agent_web_research` | no host: headless mock-model turns in a fresh copy of a capacity fixture that fetch its pages from a stub web (egress allows that host alone) |
//! | WK-008 | `agent_iris_mcp` | such turns that call an isolated iris' knowledge tools over MCP |
//! | WK-009 | `agent_documents` | such turns that read and search the fixture's documents |
//! | WK-010 | `agent_subagents` | such turns that delegate four sub-agents at once |
//!
//! A turn of WK-007 .. WK-010 leaves `tool-results.txt` beside the files its
//! script writes ([`tool_results`]), the record bench verifies by digest.

mod chat_turns;
pub mod guard;
mod instance;
mod iris;
pub mod logins;
mod meter;
mod os;
mod pacing;
mod profile;
mod report;
mod run;
mod task;
mod tool_results;
mod turns;
mod webstub;

pub use chat_turns::ChatTurns;
pub use iris::IrisMcp;
pub use pacing::Pacing;
pub use profile::Profile;
pub use report::{
    write_atomic, AtExit, InstanceResult, ProcessTree, Report, State, Totals, Turn, TurnStatus,
};
pub use run::{run, Error, Plan};
pub use task::{Task, Web};
pub use turns::{HostedTurns, InstanceRef, TurnOutcome};
