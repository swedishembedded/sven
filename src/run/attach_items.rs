// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in agent runtimes connected to a service then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The signed-in server as the terminal's attachment picker asks it
//! (SL-SPEC-012 ATT-2 to ATT-5): `sven_remote::attach_items` behind the
//! terminal's port.

use std::sync::Arc;

use futures::future::BoxFuture;
use futures::FutureExt as _;
use sven_remote::attach_items::AttachClient;
use sven_tui::{AttachService, ServiceChoice, ServiceChoices, ServiceContent, SharedAttachService};

struct Remote(Arc<AttachClient>);

impl AttachService for Remote {
    fn choices(&self, typed: String) -> BoxFuture<'static, Result<ServiceChoices, String>> {
        let client = Arc::clone(&self.0);
        async move {
            let (choices, knowledge_away) = client.choices(&typed).await?;
            Ok(ServiceChoices {
                choices: choices
                    .into_iter()
                    .map(|c| ServiceChoice {
                        group: c.group,
                        title: c.title,
                        detail: c.detail,
                        reference: c.reference,
                    })
                    .collect(),
                knowledge_away,
            })
        }
        .boxed()
    }

    fn content(&self, reference: String) -> BoxFuture<'static, Result<ServiceContent, String>> {
        let client = Arc::clone(&self.0);
        async move {
            let (name, bytes) = client.content(&reference).await?;
            Ok(ServiceContent { name, bytes })
        }
        .boxed()
    }
}

/// The signed-in server's attach reads, or none without a sign-in.
pub(crate) fn signed_in() -> Option<SharedAttachService> {
    AttachClient::signed_in()
        .map(|client| Arc::new(Remote(Arc::new(client))) as SharedAttachService)
}
