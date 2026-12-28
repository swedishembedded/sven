// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A view's context for a test: the default key map and one open
//! conversation's model, lent as a `ViewContext` the way the application
//! lends it.

use std::time::Instant;

use sven_session_store::SessionId;

use crate::keymap::{Keymap, Profile};
use crate::windows::view::{Conversation, ViewContext};

pub(crate) struct Context {
    keymap: Keymap,
    id: SessionId,
    model: sven_interaction::Model,
    now: Instant,
    transcript: crate::markdown::StyledLines,
}

impl Context {
    pub(crate) fn of(model: sven_interaction::Model) -> Self {
        Self {
            keymap: Keymap::of(Profile::Vim),
            id: SessionId::from_string("conversation-1".into()),
            model,
            now: Instant::now(),
            transcript: Vec::new(),
        }
    }

    pub(crate) fn id(&self) -> &SessionId {
        &self.id
    }

    /// Lends the context for one call, as the application does.
    pub(crate) fn with<R>(&self, work: impl FnOnce(&ViewContext) -> R) -> R {
        let conversations = [Conversation {
            id: &self.id,
            title: "the conversation",
            snapshot: self.model.snapshot(),
        }];
        work(&ViewContext {
            keymap: &self.keymap,
            ascii: false,
            now: self.now,
            subject: Some(&self.id),
            snapshot: Some(self.model.snapshot()),
            conversations: &conversations,
            anim_frame: 0,
            workdir: std::path::Path::new("."),
            transcript: &self.transcript,
            chat: None,
        })
    }
}
