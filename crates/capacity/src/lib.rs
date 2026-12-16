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
//! The four workload profiles (the capacity profiles of the bench
//! repository) map to instances as follows:
//!
//! | profile | operation | an instance is |
//! |---------|-----------|----------------|
//! | WK-003 | `sven_presence` | a `sven rc --login-file` host, connected, doing no work |
//! | WK-004 | `sven_turn` | such a host, and a closed loop of headless mock-model turns, each in a fresh copy of the bench task's workspace |
//! | WK-005 | `hosted_agent_resident` | a `sven rc --hosted --sandbox DIR` host of its own, resident |
//! | WK-006 | `hosted_agent_turn` | such a host answering messages the server sends it; see [`HostedTurns`] |

mod chat_turns;
pub mod guard;
mod instance;
pub mod logins;
mod meter;
mod os;
mod pacing;
mod profile;
mod report;
mod run;
mod task;
mod turns;

pub use chat_turns::ChatTurns;
pub use pacing::Pacing;
pub use profile::Profile;
pub use report::{
    write_atomic, InstanceResult, ProcessTree, Report, State, Totals, Turn, TurnStatus,
};
pub use run::{run, Error, Plan};
pub use task::Task;
pub use turns::{HostedTurns, InstanceRef, TurnOutcome};
