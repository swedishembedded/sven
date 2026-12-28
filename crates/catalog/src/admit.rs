// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The gate: the only decision whether an entry is loaded or started.

use serde::{Deserialize, Serialize};

use crate::types::{Entry, Generation, Kind, Move, Readiness};

/// Who asks to load or start an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requester {
    /// A person selected or typed a command.
    Person,
    /// The conversation agent, through a tool.
    Agent,
    /// A subagent, through a tool.
    Subagent,
    /// An agent step of a loop.
    LoopStep,
    /// A scheduled run that a person set up.
    Schedule,
    /// A retry or a replay of an earlier request.
    Replay,
}

/// Why the gate refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "refusal", rename_all = "snake_case")]
pub enum Refusal {
    /// Nothing of that name or id is in the generation, or it is hidden. A
    /// hidden entry is never said to exist.
    NoSuchEntry,
    /// The entry exists and cannot run here.
    Unavailable {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r#move: Option<Move>,
    },
    /// The entry changed since it was selected.
    Stale { revision: String },
    /// The request was made against an older generation.
    OldGeneration { current: u64 },
    /// Only a person starts a command; an agent loads skills and starts
    /// agents and loops.
    NotForRequester,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchEntry => f.write_str("not available"),
            Self::Unavailable { reason, .. } => write!(f, "not available: {reason}"),
            Self::Stale { .. } => f.write_str("changed since it was selected"),
            Self::OldGeneration { .. } => f.write_str("the list changed; select it again"),
            Self::NotForRequester => f.write_str("only a person can start a command"),
        }
    }
}

/// Admit the entry of `kind` that `name` names (an id, a qualified name, a
/// bare path or a unique display name).
///
/// `revision` and `generation`, when given, are what the requester saw: a
/// different current revision is `Stale` and an older generation number is
/// `OldGeneration`.
///
/// # Errors
///
/// The [`Refusal`] that says why the entry may not be loaded or started.
pub fn admit<'g>(
    generation: &'g Generation,
    kind: Kind,
    name: &str,
    revision: Option<&str>,
    seen_generation: Option<u64>,
    requester: Requester,
) -> Result<&'g Entry, Refusal> {
    if kind == Kind::Command
        && !matches!(
            requester,
            Requester::Person | Requester::Schedule | Requester::Replay
        )
    {
        return Err(Refusal::NotForRequester);
    }
    if let Some(seen) = seen_generation {
        if seen < generation.number {
            // An older selection still admits when the entry is unchanged:
            // only a changed revision is a reason to ask again.
            if revision.is_none() {
                return Err(Refusal::OldGeneration {
                    current: generation.number,
                });
            }
        }
    }
    let entry = generation.find(kind, name).ok_or(Refusal::NoSuchEntry)?;
    if let Some(seen) = revision {
        if seen != entry.revision {
            return Err(Refusal::Stale {
                revision: entry.revision.clone(),
            });
        }
    }
    match &entry.readiness {
        Readiness::Hidden => Err(Refusal::NoSuchEntry),
        Readiness::Unavailable { reason, r#move } => Err(Refusal::Unavailable {
            reason: reason.clone(),
            r#move: r#move.clone(),
        }),
        Readiness::Ready | Readiness::NeedsInput | Readiness::Review => Ok(entry),
    }
}
