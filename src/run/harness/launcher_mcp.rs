// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! MCP servers the launcher of a harness run names: HTTP servers reached from
//! the trusted process with a token the launcher gives, never from the
//! agent's confined commands, and never named by the package itself (a
//! package declares only the stdio toolkits it brings). A served run takes
//! them from its descriptor's `mcp_servers`; `sven harness run` from
//! `--mcp-server NAME=URL` and `--mcp-token-file NAME=FILE`.
//!
//! Swedish Embedded AB implements solutions for connecting confined agent
//! workflows to the services they need, under the launcher's control, for its
//! clients. If your team needs expertise in governed tool access for agents
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::collections::HashMap;

use anyhow::{bail, Result};
use sven_mcp_client::{McpServerConfig, McpTransport};

use super::package_mcp::{server_name_ok, SERVER_NAME_RULE};

/// One HTTP MCP server a launcher names for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LaunchedServer {
    pub name: String,
    pub url: String,
    /// The bearer token it is reached with, if any.
    pub token: Option<String>,
    /// The run its tool calls are told apart in (`sven/call_id`), when the
    /// launcher names one that outlives this process.
    pub call_scope: Option<String>,
}

/// Adds `launched` to `servers` (the package's own), refusing a name that is
/// not a server name or that a package server or another launched server
/// already holds, and a URL that is not http(s).
///
/// # Errors
///
/// The first refused server.
pub(super) fn add(
    servers: &mut HashMap<String, McpServerConfig>,
    launched: Vec<LaunchedServer>,
) -> Result<()> {
    for server in launched {
        let name = &server.name;
        if !server_name_ok(name) {
            bail!("MCP server `{name}`: {SERVER_NAME_RULE}");
        }
        if servers.contains_key(name) {
            bail!("MCP server `{name}` is named twice");
        }
        let url = reqwest::Url::parse(&server.url)
            .map_err(|e| anyhow::anyhow!("MCP server `{name}`: `{}`: {e}", server.url))?;
        if !matches!(url.scheme(), "http" | "https") {
            bail!(
                "MCP server `{name}`: `{}` is not an http(s) URL",
                server.url
            );
        }
        let headers = server
            .token
            .iter()
            .map(|token| ("Authorization".to_string(), format!("Bearer {token}")))
            .collect();
        servers.insert(
            name.clone(),
            McpServerConfig {
                transport: McpTransport::Http {
                    url: server.url,
                    headers,
                },
                call_scope: server.call_scope,
                ..McpServerConfig::default()
            },
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launched(name: &str, url: &str) -> LaunchedServer {
        LaunchedServer {
            name: name.into(),
            url: url.into(),
            token: Some("t".into()),
            call_scope: None,
        }
    }

    #[test]
    fn a_launched_server_is_an_http_server_reached_with_its_token() {
        let mut servers = HashMap::new();
        add(&mut servers, vec![launched("records", "https://s/api/mcp")]).unwrap();
        let McpTransport::Http { url, headers } = &servers["records"].transport else {
            panic!("an HTTP server");
        };
        assert_eq!(url, "https://s/api/mcp");
        assert_eq!(headers["Authorization"], "Bearer t");
    }

    #[test]
    fn a_bad_name_a_taken_name_or_a_url_that_is_not_http_is_refused() {
        for (name, url, says) in [
            ("has-dash", "https://s/mcp", "lowercase"),
            ("files", "file:///etc/passwd", "http"),
            ("records", "https://s/mcp", "twice"),
        ] {
            let mut servers = HashMap::new();
            servers.insert("records".to_string(), McpServerConfig::default());
            let refused = add(&mut servers, vec![launched(name, url)]).unwrap_err();
            assert!(refused.to_string().contains(says), "{name}: {refused}");
        }
    }
}
