// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping a person's long list of
// agent conversations manageable for its clients. If your team needs
// expertise in agent conversation management then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The archive of a host's conversations on the front (SL-SPEC-014 ARC-3,
//! ARC-14): which of them `session/list` holds, what each says of it, and
//! the two requests that move a conversation in or out. The state is the
//! server's; a session that only lives here has none.

use agent_client_protocol::{Error, Meta};
use serde_json::{json, Value};
use sven_control::remote::{ArchiveView, ConversationSummary};

/// The `session/list` `_meta` key that says which conversations to list:
/// `active` (the default), `all` or `archived`.
pub const ARCHIVE_META_KEY: &str = "sven.archive";
/// Request: take a conversation out of the default list, `{sessionId}`.
pub const ARCHIVE_METHOD: &str = "sven/conversation/archive";
/// Request: put an archived conversation back, `{sessionId}`.
pub const UNARCHIVE_METHOD: &str = "sven/conversation/unarchive";

/// The view a list is asked for in; a word that names none is refused rather
/// than answered with a list the client did not ask for.
pub(crate) fn view_of(meta: Option<&Meta>) -> Result<ArchiveView, Error> {
    let Some(value) = meta.and_then(|meta| meta.get(ARCHIVE_META_KEY)) else {
        return Ok(ArchiveView::Active);
    };
    value.as_str().and_then(ArchiveView::parse).ok_or_else(|| {
        Error::invalid_params().data(format!("{ARCHIVE_META_KEY} is active, all or archived"))
    })
}

/// What `_meta["sven.conversation"]` says of a listed conversation.
pub(crate) fn conversation_meta(c: &ConversationSummary) -> Value {
    json!({
        "model": c.model,
        "running": c.running,
        "waitingForApproval": c.waiting_for_approval,
        "autoApprove": c.auto_approve,
        "archived": c.archived(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(value: Value) -> Meta {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_list_is_the_default_one_unless_it_asks_for_another() {
        assert_eq!(view_of(None).unwrap(), ArchiveView::Active);
        assert_eq!(
            view_of(Some(&meta(json!({"sven.q": "x"})))).unwrap(),
            ArchiveView::Active
        );
        for (word, view) in [
            ("active", ArchiveView::Active),
            ("all", ArchiveView::All),
            ("archived", ArchiveView::Archived),
        ] {
            let asked = meta(json!({ ARCHIVE_META_KEY: word }));
            assert_eq!(view_of(Some(&asked)).unwrap(), view);
        }
        assert!(view_of(Some(&meta(json!({ARCHIVE_META_KEY: "deleted"})))).is_err());
        assert!(view_of(Some(&meta(json!({ARCHIVE_META_KEY: 1})))).is_err());
    }

    #[test]
    fn each_conversation_says_whether_it_is_archived() {
        let listed = |state: Option<&str>| ConversationSummary {
            id: uuid::Uuid::nil(),
            title: None,
            model: None,
            updated_at: None,
            running: false,
            waiting_for_approval: false,
            auto_approve: None,
            state: state.map(str::to_string),
        };
        assert_eq!(
            conversation_meta(&listed(Some("archived")))["archived"],
            true
        );
        assert_eq!(
            conversation_meta(&listed(Some("active")))["archived"],
            false
        );
        assert_eq!(conversation_meta(&listed(None))["archived"], false);
    }
}
