// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms that offer the same expert
// work in every surface and run only what each computer can really do, for
// its clients. If your team needs expertise in agent runtimes and their
// packaging then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The one catalog of a session.
//!
//! Discovery (in `sven-workspace`) and the host give this crate
//! [`Candidate`]s: every command, skill, agent and loop definition that was
//! found, each with the reasons it was refused. [`resolve`] decides, against
//! the [`Facts`] of the session, which of them can run, names the commands,
//! and returns one immutable, numbered [`Generation`]. [`admit`] is the only
//! decision whether an entry may be loaded or started, and [`menu`] is the
//! command list every surface draws, ranked by [`rank`].
//!
//! The crate does no I/O, so the terminal, the remote host and the
//! WebAssembly build compute the same answer for the same inputs.

mod admit;
mod menu;
mod names;
mod page;
mod rank;
mod resolve;
mod types;

pub use admit::{admit, Refusal, Requester};
pub use menu::{menu, rank_menu, MenuLine};
pub use names::{namespace_of, qualified_name, split_qualified};
pub use page::{page, Page};
pub use rank::{fuzzy_score, rank, Ranked};
pub use resolve::{resolve, search, Facts, ALL_EFFECTS, HOSTED_EFFECTS};
pub use types::{
    Argument, ArgumentKind, Candidate, Entry, EntryId, Generation, Kind, Move, Needs, Origin,
    Readiness, References,
};
