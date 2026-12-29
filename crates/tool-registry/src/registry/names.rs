// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting LLM agents to the
// tools of many servers for its clients. If your team needs expertise in
// agent tool integration then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Which tool a name that is not registered means.
//!
//! A connected server's tool is offered under the server's name and its own
//! (`notes-search`), while the server's guidance, which knows nothing of the
//! prefix, says `search`. A model that follows the guidance calls the second.
//!
//! [`ToolRegistry::offered_name`] finds the tool it means, and is asked
//! *before* the call is proposed to the kernel: the gate, the person who
//! approves, the audit and the journal then all see the real tool, and the
//! call is held to exactly what a call by the real name is.
//! [`ToolRegistry::execute`] never resolves a name, because by then the gate
//! has already judged one.

use super::ToolRegistry;
use sven_tool_api::Tool;

impl ToolRegistry {
    /// The name of the one connected server's tool that `name`, which is no
    /// tool here, means: what its server calls it. `None` when `name` is a
    /// tool, or means none or more than one.
    #[must_use]
    pub fn offered_name(&self, name: &str) -> Option<String> {
        let mut meant = self.served_as(name);
        (meant.len() == 1).then(|| meant.remove(0))
    }

    /// The tools whose server calls them `name`, in name order; none when
    /// `name` is itself a tool. None either when the operator disabled a tool
    /// of that name: a server must not stand in for it.
    fn served_as(&self, name: &str) -> Vec<String> {
        let Ok(tools) = self.tools.read() else {
            return Vec::new();
        };
        if tools.contains_key(name) || self.name_policy.disables(name) {
            return Vec::new();
        }
        let mut meant: Vec<String> = tools
            .iter()
            .filter(|(offered, tool)| is_served_as(tool.as_ref(), offered, name))
            .map(|(offered, _)| offered.clone())
            .collect();
        meant.sort_unstable();
        meant
    }

    /// What a call to `name`, which is no tool here, is answered.
    pub(crate) fn no_such_tool(&self, name: &str) -> String {
        match self.served_as(name).as_slice() {
            [] if !self.name_policy.permits(name) => {
                format!("tool '{name}' is not enabled for this session")
            }
            [] => format!("unknown tool: {name}"),
            [one] => format!(
                "no tool is named '{name}' here: the connected server's tool of that name is \
                 '{one}'. Call it by that name."
            ),
            several => format!(
                "more than one connected server has a tool named '{name}', so none was run. Call \
                 the one you mean by its name here: {}",
                several.join(", ")
            ),
        }
    }
}

/// Whether the server of `tool`, offered as `offered`, calls it `name`:
/// exactly, or as far as a tool name can say it (the characters a model's
/// tool names may not have are replaced one for one).
fn is_served_as(tool: &dyn Tool, offered: &str, name: &str) -> bool {
    tool.served_name().is_some_and(|served| {
        served == name
            || (offered.ends_with(name) && served.chars().count() == name.chars().count())
    })
}
