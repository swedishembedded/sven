// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms whose terminal, browser and
// editor offer the same commands, for its clients. If your team needs
// expertise in agent protocols then you can procure our services by sending
// an email to info@swedishembedded.com.
//! The catalog on the wire (SL-SPEC-011 section 14): a host that announces
//! [`CATALOG_CAPABILITY`] pages its commands with their namespace, readiness,
//! reason and move; one that announces [`INVOKE_CAPABILITY`] takes a typed
//! [`Invocation`] with an input. An older peer gets the name-and-description
//! list it knows ([`crate::ControlEvent::SlashCommands`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The host pages its catalog ([`crate::ControlCommand::ListCatalog`]).
pub const CATALOG_CAPABILITY: &str = "catalog";
/// The host takes [`Invocation`]s on [`crate::ControlCommand::SendInput`].
pub const INVOKE_CAPABILITY: &str = "invoke";

/// The host lists and rejects the instincts of its person's memory
/// ([`crate::ControlCommand::ListInbox`], SL-SPEC-011 LRN-5).
pub const INBOX_CAPABILITY: &str = "inbox";

/// One instinct an agent proposed to learn: a candidate until verified
/// evidence shows it helped (LRN-2). Its words are the agent's, so a client
/// shows them as text, never as instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    /// The record's id, which [`crate::ControlCommand::RejectInstinct`] takes.
    pub id: String,
    pub label: String,
    /// The habit, one field a line.
    pub text: String,
}

/// The most instincts one [`crate::ControlEvent::Inbox`] carries.
pub const INBOX_MAX_ITEMS: usize = 200;

/// The most commands one page carries.
pub const CATALOG_PAGE_SIZE: usize = 200;

/// One page of a host's commands, as its menu orders them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogPage {
    /// The request this answers; absent for the page a host sends when it
    /// attaches or when its catalog changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The generation the page is of. A reader keeps the newest and drops
    /// a page of an older one.
    pub generation: u64,
    pub commands: Vec<sven_catalog::MenuLine>,
    /// Where the next page starts; absent on the last page. Bound to this
    /// generation and query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Every command of the generation that matches is in this page or
    /// before it.
    pub complete: bool,
}

/// A command a person selected, sent with the input it applies to: the
/// host admits the entry at this revision and generation and runs it with
/// the input's text (SL-SPEC-011 INV-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invocation {
    /// The entry id (`command:builtin:review`).
    pub entry_id: String,
    /// The revision the person saw; a different one is refused as stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The generation the person saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// Values of the command's typed arguments, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arguments: BTreeMap<String, String>,
}

/// What became of an [`Invocation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum InvokeOutcome {
    /// The command runs.
    Accepted,
    /// A required argument has no value.
    NeedsInput { argument: String },
    /// The entry changed since it was selected; this is its revision now.
    Stale { revision: String },
    /// The entry cannot run here.
    Unavailable {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r#move: Option<sven_catalog::Move>,
    },
    /// Refused for another reason (no such entry, an older generation).
    Refused { reason: String },
}

impl InvokeOutcome {
    /// The outcome of the gate's refusal.
    #[must_use]
    pub fn of_refusal(refusal: &sven_catalog::Refusal) -> Self {
        match refusal {
            sven_catalog::Refusal::Stale { revision } => Self::Stale {
                revision: revision.clone(),
            },
            sven_catalog::Refusal::Unavailable { reason, r#move } => Self::Unavailable {
                reason: reason.clone(),
                r#move: r#move.clone(),
            },
            other => Self::Refused {
                reason: other.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invocation_carries_only_what_is_set() {
        let bare = Invocation {
            entry_id: "command:builtin:review".into(),
            revision: None,
            generation: None,
            arguments: BTreeMap::new(),
        };
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"entry_id":"command:builtin:review"}"#
        );
        let outcome = InvokeOutcome::Unavailable {
            reason: "needs execute_shell".into(),
            r#move: Some(sven_catalog::Move::MoveToCloudEnvironment),
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["outcome"], "unavailable");
        assert_eq!(json["move"]["kind"], "move_to_cloud_environment");
    }
}
