// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What a thread's requests are sent with, put together from what each
//! request says changed (the `request_context` entry).

use std::collections::{HashMap, HashSet};

use sven_vocab::served_prompt::ServedPrompt;

use crate::body::{Body, Content};

/// What a thread's requests are sent with beside its messages, put together
/// from what each request says changed.
#[derive(Debug, Default)]
pub(crate) struct Offered {
    system: Vec<String>,
    /// The digests of the tools offered, in order.
    tools: Vec<String>,
    /// Every definition seen, by its digest.
    definitions: HashMap<String, serde_json::Value>,
}

impl Offered {
    /// Takes what `served` says changed.
    pub(crate) fn take(&mut self, served: &ServedPrompt) {
        if let Some(system) = &served.system {
            self.system.clone_from(system);
        }
        if let Some(tools) = &served.tools {
            // A thread defines each tool once. Its first request defines all
            // it offers, also where this fold saw them on an earlier build.
            let mut seen = HashSet::new();
            let offered: Vec<&String> = tools.iter().filter(|d| seen.insert(*d)).collect();
            let all = offered.len() == served.tool_definitions.len();
            let defined: Vec<String> = offered
                .into_iter()
                .filter(|d| all || !self.definitions.contains_key(*d))
                .cloned()
                .collect();
            self.definitions
                .extend(defined.into_iter().zip(served.tool_definitions.clone()));
            self.tools.clone_from(tools);
        }
    }

    pub(crate) fn body(&self, model: Option<String>) -> Body {
        let tools: Vec<&serde_json::Value> = self
            .tools
            .iter()
            .filter_map(|digest| self.definitions.get(digest))
            .collect();
        Body::RequestContext {
            model,
            system: self.system.iter().map(Content::text).collect(),
            tools: Content::text(serde_json::json!(tools).to_string()),
        }
    }
}
