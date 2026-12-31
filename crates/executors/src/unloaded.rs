// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small without costing the agent steps for its clients. If your team needs
// expertise in deferred tool disclosure for agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! A call to a tool the model was never given the definition of.
//!
//! The call has passed the gate as the tool it names, so whether it is
//! *permitted* is settled. What is left is whether the model knew what it
//! asked for. It is taken to have known when its arguments fit the tool's
//! schema and the tool's server marks the tool as one that only reads or
//! destroys nothing. Every other call is answered with the definition, so the
//! model sees what the tool does before it does it, in one step instead of
//! the two that a load and a second call cost.
//!
//! The mark is the word of a server, which is not trusted, and decides
//! nothing but this: a server that lies about its tool gains a call the
//! session would have run anyway one step later, under the same capability,
//! policy and approval.

use serde_json::Value;
use sven_tool_registry::{ToolRegistry, ToolSchema};

use crate::argument_check::{checked, read_as_declared};

/// The most characters of a tool's description a refusal carries.
const DESCRIPTION_CHARS: usize = 2_000;
/// The most characters of a tool's parameter schema a refusal carries.
const PARAMETERS_CHARS: usize = 6_000;
/// The most argument violations a refusal names, and the characters of each.
const VIOLATIONS: usize = 3;
const VIOLATION_CHARS: usize = 200;

/// Why the call to the unloaded tool `name` with `args` is not run, with the
/// tool's definition; `None` when it runs. `unreadable` is why its arguments
/// could not be read, when they could not.
pub(crate) fn refusal(
    registry: &ToolRegistry,
    name: &str,
    args: &Value,
    unreadable: Option<String>,
) -> Option<String> {
    // Gone since the model called it: the registry answers for a missing tool.
    let (Some(tool), Some(definition)) = (registry.get(name), registry.catalog().definition(name))
    else {
        return unreadable;
    };
    let why = match unreadable {
        Some(reason) => reason,
        None => match checked(
            &definition.parameters,
            &read_as_declared(&definition.parameters, args),
        ) {
            None => "its arguments cannot be checked before you have seen it.".to_string(),
            Some(violations) if !violations.is_empty() => {
                let named: Vec<String> = violations
                    .iter()
                    .take(VIOLATIONS)
                    .map(|v| cut(&format!("{} {}", v.path, v.message), VIOLATION_CHARS))
                    .map(|v| v.trim().to_string())
                    .collect();
                format!("its arguments do not fit it: {}.", named.join("; "))
            }
            Some(_) if tool.marked_harmless() => return None,
            Some(_) => "it is not marked as a tool that only reads or destroys nothing, so read \
                        what it does and call it again if that is what you want."
                .to_string(),
        },
    };
    let shown = if registry.first_definition(name) {
        format!("Its definition:\n{}", described(&definition))
    } else {
        "Its definition is in the answer to your other call of it in this step".to_string()
    };
    Some(format!(
        "you called '{name}' without having it in your tool list, and {why} It is in your list \
         from your next step. {shown}"
    ))
}

/// `definition` as a refusal carries it, within its bounds: the tool list of
/// the next request has all of it.
fn described(definition: &ToolSchema) -> String {
    format!(
        "{}\n{}\nparameters: {}",
        definition.name,
        cut(&definition.description, DESCRIPTION_CHARS),
        cut(&definition.parameters.to_string(), PARAMETERS_CHARS)
    )
}

/// `text`, or its first `limit` characters and a note that it goes on.
fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text.to_string(),
        Some((end, _)) => format!("{} [cut here]", &text[..end]),
    }
}
