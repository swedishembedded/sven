// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one conversation
// from every surface, for its clients. If your team needs expertise in
// agent runtimes connected to a service then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The account's conversations on the signed-in server, behind the
//! terminal's port (SL-SPEC-004 TUI-26): listed from the person's
//! conversations, and attached to through the same agent as
//! `sven rc attach --tui` (`remote::attached_agent`).

use std::sync::Arc;

use futures::future::BoxFuture;
use futures::FutureExt as _;
use sven_control::remote::{NewConversation, NewPersonConversation, PersonPlace};
use sven_tui::{
    AgentTask, ServiceConversation, ServiceConversations, ServicePlace, SharedServiceConversations,
};

/// How many of the account's conversations the library lists: its first page.
const LISTED: usize = 100;

struct Remote(sven_remote::RemoteClient);

/// A place of the server as the list shows it: what it is, and whether it is
/// connected now.
fn place_of(place: PersonPlace) -> ServicePlace {
    let what = match place.kind.as_str() {
        "environment" => "cloud environment",
        "machine" => "directory on a computer",
        other => other,
    };
    let state = match (place.status.as_deref(), place.online) {
        (Some(status), _) => status.to_string(),
        (None, true) => "connected".to_string(),
        (None, false) => "not connected".to_string(),
    };
    ServicePlace {
        id: place.id.to_string(),
        name: place.name,
        detail: format!("{what}, {state}"),
    }
}

impl ServiceConversations for Remote {
    fn list(&self) -> BoxFuture<'static, Result<Vec<ServiceConversation>, String>> {
        let client = self.0.clone();
        async move {
            let page = client
                .person_conversations(None)
                .await
                .map_err(|e| format!("the server's conversations could not be listed: {e:#}"))?;
            Ok(page
                .conversations
                .into_iter()
                .take(LISTED)
                .map(|c| ServiceConversation {
                    archived: c.state == "archived",
                    id: c.id.to_string(),
                    updated_at: chrono::DateTime::parse_from_rfc3339(&c.updated_at)
                        .map(|t| t.with_timezone(&chrono::Utc))
                        .unwrap_or_default(),
                    title: c.title,
                })
                .collect())
        }
        .boxed()
    }

    fn archive(&self, id: &str, archived: bool) -> BoxFuture<'static, Result<(), String>> {
        let client = self.0.clone();
        let id = id.parse::<uuid::Uuid>();
        async move {
            let id = id.map_err(|_| "that is not a conversation of the server".to_string())?;
            client
                .archive_conversation(id, archived)
                .await
                .map_err(|e| format!("{e:#}"))
        }
        .boxed()
    }

    fn places(&self) -> BoxFuture<'static, Result<Vec<ServicePlace>, String>> {
        let client = self.0.clone();
        async move {
            let listed = client.person_places().await.map_err(|e| format!("{e:#}"))?;
            Ok(listed.places.into_iter().map(place_of).collect())
        }
        .boxed()
    }

    fn start_in(&self, place: &str) -> BoxFuture<'static, Result<ServiceConversation, String>> {
        let client = self.0.clone();
        let place = place.parse::<uuid::Uuid>();
        async move {
            let environment_id =
                place.map_err(|_| "that is not a place of the server".to_string())?;
            // The terminal chooses the id, so a start sent again names the
            // same conversation.
            let id = uuid::Uuid::new_v4();
            let started = client
                .start_person_conversation(&NewPersonConversation {
                    environment_id,
                    new: NewConversation {
                        id: Some(id),
                        origin: Some("terminal".into()),
                        ..NewConversation::default()
                    },
                })
                .await
                .map_err(|e| format!("{e:#}"))?;
            Ok(ServiceConversation {
                id: started.id.to_string(),
                title: started.title.unwrap_or_else(|| "New chat".into()),
                updated_at: chrono::Utc::now(),
                archived: false,
            })
        }
        .boxed()
    }

    fn attach(&self, id: &str) -> Option<AgentTask> {
        super::remote::attached_agent(id.parse().ok()?).ok()
    }
}

/// The signed-in server's conversations, or none without a sign-in.
pub(crate) fn signed_in() -> Option<SharedServiceConversations> {
    let login = sven_remote::login::load().ok().flatten()?;
    let client = sven_remote::RemoteClient::new(&login.control_url, &login.token).ok()?;
    Some(Arc::new(Remote(client)))
}
