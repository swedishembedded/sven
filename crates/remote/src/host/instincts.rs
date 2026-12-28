// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that learn under their operator's
// control, for its clients. If your team needs expertise in self-improving
// agents with a human in the loop then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The inbox for the server (SL-SPEC-011 LRN-5): the instincts agents
//! proposed into the memory of the person this host runs for, listed and
//! rejected on their request, so the browser shows the same inbox as the
//! terminal and the editor. Rejecting removes; nothing here makes an
//! instinct active (LRN-2).

use std::path::Path;

use sven_control::catalog::{InboxItem, INBOX_MAX_ITEMS};
use sven_control::ControlEvent;

use super::context::SessionContext;
use super::upload::Upload;

/// The longest request id answered; a longer one cannot be echoed.
const MAX_REQUEST_ID_CHARS: usize = 100;

/// Answers a [`sven_control::ControlCommand::ListInbox`] (`reject` absent) or
/// a [`sven_control::ControlCommand::RejectInstinct`], off the router.
pub(super) fn spawn(context: &SessionContext, request_id: String, reject: Option<String>) {
    if request_id.chars().count() > MAX_REQUEST_ID_CHARS {
        tracing::warn!("an inbox request with an overlong request id is dropped");
        return;
    }
    let uploads = context.uploads.clone();
    tokio::spawn(async move {
        let home = sven_workspace::home_for_discovery();
        let event = answer(home.as_deref(), request_id, reject.as_deref()).await;
        if uploads.try_send(Upload::Event(Box::new(event))).is_err() {
            tracing::warn!("the uploader is full or stopped; an inbox answer is dropped");
        }
    });
}

/// The inbox below `home` after rejecting `reject`, as the answer to
/// `request_id`. A refused rejection is said, and the inbox still listed.
pub(super) async fn answer(
    home: Option<&Path>,
    request_id: String,
    reject: Option<&str>,
) -> ControlEvent {
    let Some(home) = home else {
        return ControlEvent::Inbox {
            request_id,
            items: Vec::new(),
            refused: reject.map(|_| "this host has no home directory with a memory".to_owned()),
        };
    };
    let refused = match reject {
        Some(id) => sven_bootstrap::inbox::reject(home, id)
            .await
            .err()
            .map(|e| e.to_string()),
        None => None,
    };
    let (items, refused) = match sven_bootstrap::inbox::instincts(home).await {
        Ok(items) => (items, refused),
        Err(error) => (
            Vec::new(),
            Some(refused.unwrap_or_else(|| format!("the memory could not be read: {error}"))),
        ),
    };
    ControlEvent::Inbox {
        request_id,
        items: items
            .into_iter()
            .take(INBOX_MAX_ITEMS)
            .map(|item| InboxItem {
                id: item.id,
                label: item.label,
                text: item.text,
            })
            .collect(),
        refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host with an empty home lists no instincts, and a rejection there
    /// is refused with its reason rather than reported as done.
    #[tokio::test]
    async fn an_empty_memory_lists_nothing_and_refuses_a_rejection() {
        let home = tempfile::tempdir().unwrap();
        let ControlEvent::Inbox {
            request_id,
            items,
            refused,
        } = answer(Some(home.path()), "i1".into(), None).await
        else {
            panic!("an inbox answer");
        };
        assert_eq!((request_id.as_str(), items.len(), refused), ("i1", 0, None));
        let ControlEvent::Inbox { items, refused, .. } =
            answer(Some(home.path()), "i2".into(), Some("instinct-1")).await
        else {
            panic!("an inbox answer");
        };
        assert!(items.is_empty());
        assert!(
            refused.is_some_and(|r| r.contains("instinct-1")),
            "the refusal names the instinct"
        );
    }
}
