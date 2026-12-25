// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for getting an agent to the tools
// a person named, without a search, for its clients. If your team needs
// expertise in agent tool disclosure then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The tools a person named in their message, as the service they use says
//! it with each message: the start of their names (`<server>-<account>__`),
//! handed from the host that hears it to the turn executor, which turns them
//! into the tools there are at that turn and loads those, once: a mention is
//! a load done by the person, not a standing claim on a prefix.

use std::sync::{Arc, RwLock};

/// The most prefixes held for one turn. The first ones stay: a message that
/// names this many has named enough to offer what it was asked.
pub const MAX_MENTIONED_PREFIXES: usize = 32;

/// The longest prefix kept; a tool's name is bounded well below it.
pub const MAX_PREFIX_BYTES: usize = 128;

/// How many bytes of tool definitions (name, description, parameter schema)
/// one mentioned app may add to a request. An app within it is loaded whole;
/// one beyond it is loaded best match first and leaves the rest to a search,
/// so a server with hundreds of tools cannot fill the context. Sized for a
/// full-featured app: a large knowledge server bounds its whole catalogue at
/// 64,000 characters.
pub const MENTION_BUDGET_BYTES: usize = 96 * 1024;

/// The prefixes of the tool names a person mentioned, held until the turn
/// executor takes them ([`Self::take`]). Clones share one queue.
#[derive(Clone, Default)]
pub struct MentionedTools(Arc<RwLock<Vec<String>>>);

/// Whether `prefix` can start a tool's name: plain name characters, not
/// empty, not long. Anything else is a claim about nothing.
#[must_use]
pub fn is_tool_prefix(prefix: &str) -> bool {
    !prefix.is_empty()
        && prefix.len() <= MAX_PREFIX_BYTES
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `prefix` is the start of one account's tool names as a service
/// says it: `<app>_<account>__`, whole, so it can name the tools of no other
/// account (`a` would name every app starting with that letter, and
/// `notes_main` also `notes_main2__…`).
#[must_use]
pub fn is_account_prefix(prefix: &str) -> bool {
    is_tool_prefix(prefix) && prefix.len() > 2 && prefix.ends_with("__")
}

impl MentionedTools {
    /// Adds the prefixes that can start a tool's name and are not held yet,
    /// up to [`MAX_MENTIONED_PREFIXES`] in all; the rest are ignored.
    pub fn add<I, S>(&self, prefixes: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut kept = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for prefix in prefixes {
            let prefix = prefix.as_ref();
            if kept.len() < MAX_MENTIONED_PREFIXES
                && is_tool_prefix(prefix)
                && !kept.iter().any(|k| k == prefix)
            {
                kept.push(prefix.to_owned());
            }
        }
    }

    /// The prefixes held, in the order they were first named.
    #[must_use]
    pub fn prefixes(&self) -> Vec<String> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Hands over the prefixes held and forgets them: each mention is acted
    /// on once.
    #[must_use]
    pub fn take(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .0
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl std::fmt::Debug for MentionedTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MentionedTools")
            .field(&self.prefixes())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_taken_is_forgotten_so_a_mention_is_acted_on_once() {
        let held = MentionedTools::default();
        held.add(["srv-a__"]);
        assert_eq!(held.take(), ["srv-a__"]);
        assert!(held.take().is_empty());
        held.add(["srv-a__"]);
        assert_eq!(held.take(), ["srv-a__"], "named again, it is held again");
    }

    #[test]
    fn a_clone_sees_what_was_added_once_each_in_the_order_named() {
        let held = MentionedTools::default();
        let seen = held.clone();
        held.add(["connectors-notes_main__", "connectors-github_work__"]);
        held.add(["connectors-notes_main__"]);
        assert_eq!(
            seen.prefixes(),
            ["connectors-notes_main__", "connectors-github_work__"]
        );
    }

    #[test]
    fn what_cannot_start_a_tool_name_is_ignored() {
        let held = MentionedTools::default();
        held.add([
            "",
            "has space",
            "slash/er",
            "*",
            &"x".repeat(MAX_PREFIX_BYTES + 1),
        ]);
        assert!(held.prefixes().is_empty());
        held.add(["ok-name_1__"]);
        assert_eq!(held.prefixes(), ["ok-name_1__"]);
    }

    #[test]
    fn an_account_prefix_is_whole_so_it_names_one_accounts_tools() {
        assert!(is_account_prefix("notes_main__"));
        for partial in ["", "__", "n", "notes_main", "notes_main_", "notes main__"] {
            assert!(!is_account_prefix(partial), "{partial:?}");
        }
    }

    #[test]
    fn the_set_is_bounded_and_keeps_the_first_named() {
        let held = MentionedTools::default();
        held.add((0..MAX_MENTIONED_PREFIXES + 5).map(|n| format!("srv-a{n}__")));
        let kept = held.prefixes();
        assert_eq!(kept.len(), MAX_MENTIONED_PREFIXES);
        assert_eq!(kept[0], "srv-a0__");
    }
}
