// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The tools the environment a host runs in gives its sessions while it is
//! there: an editor's tools (open files, problems, language servers), served
//! as an MCP server by the editor window that supervises the host. A window
//! comes and goes while the host stays, so these are registered at runtime,
//! not configured: a session opened after a change has the current set, and
//! every idle session is let go when the set changes, so its next message
//! opens it again with the tools that exist now. A session in the middle of a
//! turn keeps what it had until it is idle.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use sven_bootstrap::Config;
use sven_mcp_client::McpServerConfig;
use tokio::sync::Notify;

/// One environment's tools: an MCP server, and which of its tools every
/// request offers in full (by their unprefixed names).
#[derive(Debug, Clone)]
pub struct EnvironmentTools {
    pub server: McpServerConfig,
    pub preload: Vec<String>,
}

/// The environments' tools, by the name their tools are prefixed with.
#[derive(Default)]
pub(crate) struct Environment {
    tools: RwLock<BTreeMap<String, EnvironmentTools>>,
    /// Told when the set changes.
    pub(crate) changed: Notify,
}

impl Environment {
    /// Sets (`Some`) or withdraws (`None`) the tools named `name`.
    pub(crate) fn set(&self, name: &str, tools: Option<EnvironmentTools>) {
        {
            let mut all = self
                .tools
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match tools {
                Some(tools) => {
                    all.insert(name.to_string(), tools);
                }
                None => {
                    if all.remove(name).is_none() {
                        return;
                    }
                }
            }
        }
        self.changed.notify_one();
    }

    /// `base` with the environments' tools added: their servers, and their
    /// preloaded tools under the names sessions register them as
    /// (`<server>-<tool>`). A server configured under the same name wins.
    pub(crate) fn merged(&self, base: &Arc<Config>) -> Arc<Config> {
        let all = self
            .tools
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if all.is_empty() {
            return Arc::clone(base);
        }
        let mut config = (**base).clone();
        for (name, tools) in all.iter() {
            if config.mcp_servers.contains_key(name) {
                continue;
            }
            config
                .mcp_servers
                .insert(name.clone(), tools.server.clone());
            config
                .tools
                .preload
                .extend(tools.preload.iter().map(|tool| format!("{name}-{tool}")));
        }
        Arc::new(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(url: &str) -> McpServerConfig {
        serde_json::from_value(serde_json::json!({
            "transport": {"type": "http", "url": url}
        }))
        .unwrap()
    }

    #[test]
    fn sessions_get_the_environments_tools_while_they_are_there() {
        let environment = Environment::default();
        let base = Arc::new(Config::default());
        assert!(
            Arc::ptr_eq(&environment.merged(&base), &base),
            "nothing added"
        );

        environment.set(
            "vscode",
            Some(EnvironmentTools {
                server: server("http://127.0.0.1:1/mcp"),
                preload: vec!["editor_context".into()],
            }),
        );
        let merged = environment.merged(&base);
        assert!(merged.mcp_servers.contains_key("vscode"));
        assert_eq!(merged.tools.preload, ["vscode-editor_context"]);

        // The window closed: its tools are gone.
        environment.set("vscode", None);
        assert!(!environment.merged(&base).mcp_servers.contains_key("vscode"));
    }

    #[test]
    fn a_configured_server_of_the_same_name_wins() {
        let environment = Environment::default();
        let mut base = Config::default();
        base.mcp_servers
            .insert("vscode".into(), server("http://configured/mcp"));
        let base = Arc::new(base);
        environment.set(
            "vscode",
            Some(EnvironmentTools {
                server: server("http://127.0.0.1:1/mcp"),
                preload: vec!["editor_context".into()],
            }),
        );
        let merged = environment.merged(&base);
        assert!(merged.tools.preload.is_empty());
        assert!(matches!(
            &merged.mcp_servers["vscode"].transport,
            sven_mcp_client::McpTransport::Http { url, .. } if url == "http://configured/mcp"
        ));
    }

    #[tokio::test]
    async fn a_change_is_told() {
        let environment = Arc::new(Environment::default());
        let told = {
            let environment = Arc::clone(&environment);
            tokio::spawn(async move { environment.changed.notified().await })
        };
        tokio::task::yield_now().await;
        environment.set(
            "vscode",
            Some(EnvironmentTools {
                server: server("http://127.0.0.1:1/mcp"),
                preload: Vec::new(),
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(15), told)
            .await
            .unwrap()
            .unwrap();
    }
}
