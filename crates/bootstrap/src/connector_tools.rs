// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent ask a person
// to connect a tool server without the agent ever acting for them, for its
// clients. If your team needs expertise in consent flows for MCP connectors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The `connector_find` and `connector_auth` tools of a session: offered
//! only where the session has someone to connect servers for, and asking the
//! person through the session's own question channel.

use std::sync::Arc;

use sven_mcp_client::connect::ConnectorProvider;
use sven_tool_registry::ToolRegistry;
use sven_tools_agent::{ConnectorAuthTool, ConnectorFindTool, Person};

use crate::context::Questions;

/// Registers the pair when the session has a provider. Only a surface that
/// answers while the run waits can be asked; a parked, absent or unavailable
/// question channel is nobody, and `connector_auth` then ends at once with
/// `authentication_required`.
pub(crate) fn register(
    reg: &mut ToolRegistry,
    provider: Option<Arc<dyn ConnectorProvider>>,
    questions: &Questions,
) {
    let Some(provider) = provider else { return };
    let person = match questions {
        Questions::Answered(tx) => Person::Asked(tx.clone()),
        Questions::Parked | Questions::NoUser | Questions::Unavailable => Person::Nobody,
    };
    reg.register(ConnectorFindTool::new(Arc::clone(&provider)));
    reg.register(ConnectorAuthTool::new(provider, person));
}
