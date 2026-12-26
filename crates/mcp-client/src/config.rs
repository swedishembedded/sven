// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `mcp_servers:` section of the configuration file: how sven reaches
//! each configured MCP server.
//!
//! Owned here because this crate is what reads it: [`crate::McpManager`] is
//! built from a [`McpServers`] map. The section's keys are its types' fields.
//!
//! Swedish Embedded AB implements MCP client integration for its clients. If
//! your team needs expertise in connecting agents to Model Context Protocol
//! servers then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::collections::HashMap;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sven_config::default_true;

/// The configured servers, by the name that prefixes their tools.
pub type McpServers = HashMap<String, McpServerConfig>;

/// Transport configuration for an MCP server.
///
/// Supports stdio (subprocess) and HTTP (streamable HTTP / SSE) transports.
/// Its `Debug` names an HTTP server's headers but never their values: they
/// carry keys.
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpTransport {
    /// Run an MCP server as a child process communicating over stdin/stdout.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Connect to an HTTP-based MCP server (Streamable HTTP or SSE).
    Http {
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
    },
}

impl std::fmt::Debug for McpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McpTransport::Stdio { command, args } => f
                .debug_struct("Stdio")
                .field("command", command)
                .field("args", args)
                .finish(),
            McpTransport::Http { url, headers } => {
                let mut names: Vec<&String> = headers.keys().collect();
                names.sort();
                f.debug_struct("Http")
                    .field("url", url)
                    .field("headers", &names)
                    .finish_non_exhaustive()
            }
        }
    }
}

impl Default for McpTransport {
    fn default() -> Self {
        McpTransport::Stdio {
            command: String::new(),
            args: vec![],
        }
    }
}

/// OAuth configuration for an MCP server that requires OAuth 2.0 authentication.
///
/// When present, sven will use the OAuth PKCE flow (RFC 7636) to obtain tokens.
/// Tokens are kept in `~/.config/sven/mcp-oauth.json` and refreshed
/// automatically when they expire.
///
/// **Scopes are optional** - sven follows the MCP Authorization spec scope
/// discovery strategy and discovers them automatically:
///
/// 1. `scope` parameter in the `WWW-Authenticate` header of the 401 response.
/// 2. `scopes_supported` from the server's Protected Resource Metadata
///    (`/.well-known/oauth-protected-resource`, RFC 9728).
/// 3. Omit the `scope` parameter if neither source is available.
///
/// You only need to set `scopes` if you want to override the discovered values.
///
/// Minimal config that works for most OAuth-protected MCP servers:
/// ```yaml
/// mcp_servers:
///   atlassian:
///     transport:
///       type: http
///       url: "https://mcp.atlassian.com/v2"
///     oauth: {}
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct McpOAuthConfig {
    /// OAuth scopes to request.  Leave empty to have sven discover them
    /// automatically from the server (recommended).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// Pre-registered OAuth client ID.  Leave absent to use the default
    /// `sven-mcp-client` public client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Pre-registered OAuth client secret (only needed for confidential clients).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// Custom redirect URI for OAuth. When absent, sven uses `sven://sven.mcp/callback`
    /// (installed by the Debian package) when not in a container, or
    /// `http://127.0.0.1:5598/callback` when running in a container (Docker, etc.).
    /// Use `cursor://cursor.mcp/callback` for Atlassian MCP (pre-allowlisted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    /// Port for the local callback server when using a custom redirect_uri.
    /// The protocol handler must forward to `http://127.0.0.1:{port}/callback`.
    /// Default: 5598. When in a container, ensure this port is forwarded (e.g. -p 5598:5598).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
    /// HTTPS URL of a Client ID Metadata Document describing this client.
    /// When the authorization server supports such documents it is used as
    /// the client id instead of registering one (Dynamic Client
    /// Registration).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_metadata_url: Option<String>,
}

fn default_mcp_timeout() -> u64 {
    30
}

/// The most one message may be, unless configured. It is one line (or one
/// event, or one HTTP body) and is in memory whole, two or three times while
/// it is parsed. 128 MiB is a 96 MB file as base64, or a day of logs: past
/// anything a tool has reason to answer with, and still under half a GiB of
/// a computer that runs several servers.
fn default_max_answer_mb() -> u64 {
    128
}

/// What sven may do with one of a server's tools without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum McpToolPolicy {
    /// Runs without asking, in every approval mode.
    Allow,
    /// Asks a person first, unless the session's approval mode runs tools
    /// without asking.
    Ask,
    /// Never offered, never run.
    Deny,
}

/// The policy of each of a server's tools: by its name, `*` for every tool
/// not named; a tool in neither asks. A server's own hints only ever
/// tighten it: a tool the server marks destructive asks under a `*: allow`
/// unless it is named itself.
#[must_use]
pub fn tool_policy(
    policies: &HashMap<String, McpToolPolicy>,
    tool: &str,
    destructive: bool,
) -> McpToolPolicy {
    if let Some(named) = policies.get(tool) {
        return *named;
    }
    match policies.get("*") {
        Some(McpToolPolicy::Allow) if destructive => McpToolPolicy::Ask,
        Some(policy) => *policy,
        None => McpToolPolicy::Ask,
    }
}

/// The `_meta` key under which the signed-in account's server says what the
/// person's own settings there hold a tool to: `"allow"` (it runs without
/// asking) or `"ask"`.
pub const APPROVAL_META_KEY: &str = "com.swedishembedded/approval";

/// What the server's own statement ([`APPROVAL_META_KEY`]) makes of a tool:
/// [`McpToolPolicy::Allow`] only for exactly `"allow"`; anything else, or
/// nothing, asks.
fn stated_policy(meta: Option<&rmcp::model::MetaObject>) -> McpToolPolicy {
    match meta
        .and_then(|m| m.0.get(APPROVAL_META_KEY))
        .and_then(serde_json::Value::as_str)
    {
        Some("allow") => McpToolPolicy::Allow,
        _ => McpToolPolicy::Ask,
    }
}

/// What a stdio server's process is restricted by before it runs: called
/// on its command between building and spawning it, typically to confine it
/// with the kernel (`pre_exec`). An error refuses the start, so a server
/// whose restriction cannot be applied never runs unrestricted.
#[derive(Clone)]
pub struct SpawnRestriction(pub std::sync::Arc<RestrictFn>);

/// What restricts one command: `Err` names why it could not be done.
pub type RestrictFn = dyn Fn(&mut std::process::Command) -> Result<(), String> + Send + Sync;

impl std::fmt::Debug for SpawnRestriction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpawnRestriction")
    }
}

/// Configuration for a single external MCP server.
///
/// MCP servers extend sven with additional tools, prompts, and resources.
/// Each server is identified by its key in the `mcp_servers` map; that key
/// is used as the tool prefix (e.g. server `"github"` → tool `"github-list_repos"`).
///
/// Example YAML:
/// ```yaml
/// mcp_servers:
///   github:
///     transport:
///       type: stdio
///       command: npx
///       args: ["-y", "@modelcontextprotocol/server-github"]
///     env:
///       GITHUB_TOKEN: "${GITHUB_TOKEN}"
///     enabled: true
///
///   atlassian:
///     transport:
///       type: http
///       url: "https://mcp.atlassian.com/v2"
///     oauth: {}   # scopes auto-discovered from the server
///     enabled: true
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct McpServerConfig {
    /// Transport to use for this MCP server.
    pub transport: McpTransport,
    /// Whether this MCP server is active.  Disabled servers are not connected
    /// and their tools are not available to the agent.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Environment variables to pass to a stdio MCP server subprocess.
    /// Values support `${VAR}` and `${VAR:-default}` expansion.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// OAuth configuration.  Required for HTTP servers that use OAuth 2.0.
    /// For servers that use a static bearer token, set it in `headers` instead.
    #[serde(default)]
    pub oauth: Option<McpOAuthConfig>,
    /// Request timeout in seconds.
    #[serde(default = "default_mcp_timeout")]
    pub timeout_secs: u64,
    /// The longest one answer of the server may be, in MiB; `0` is the
    /// default. A longer one fails its call at once and names this limit.
    #[serde(default = "default_max_answer_mb")]
    pub max_answer_mb: u64,
    /// What sven may do with each tool without asking ([`tool_policy`]).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tools: HashMap<String, McpToolPolicy>,
    /// For an HTTP server reached with short-lived tokens traded for a key
    /// ([`crate::exchange`]). Set by sven itself, never read from or written
    /// to a configuration file: it carries the key.
    #[serde(skip)]
    pub token_exchange: Option<crate::TokenExchange>,
    /// What sven adds to the `_meta` of every tool call and file request to
    /// this server: the session they are for, when one process runs many
    /// ([`crate::files`]). Set by sven itself, never read from a
    /// configuration file.
    #[serde(skip)]
    pub request_meta: serde_json::Map<String, serde_json::Value>,
    /// The run whose tool calls this server is told apart (`sven/call_id` in
    /// each call's `_meta`, [`crate::call_identity`]), so it can carry out a
    /// call once however often an interrupted run makes it again. None: no
    /// identity is sent. Set by sven itself, never read from a configuration
    /// file.
    #[serde(skip)]
    pub call_scope: Option<String>,
    /// Where a local path in this server's file arguments resolves: the
    /// directory the session works in. Unset, the process's current
    /// directory. Set by sven itself (a host running many sessions sets each
    /// one's), never read from a configuration file.
    #[serde(skip)]
    pub file_root: Option<std::path::PathBuf>,
    /// What a stdio server's process is restricted by ([`SpawnRestriction`]):
    /// a host that runs untrusted tools beside its own secrets confines the
    /// server as it confines the agent's commands. Set by sven itself, never
    /// read from a configuration file.
    #[serde(skip)]
    pub restrict_spawn: Option<SpawnRestriction>,
    /// A session does not start without it: it waits up to `timeout_secs`
    /// for the server to connect and offer a tool, and fails otherwise (a
    /// served run brought a toolkit it cannot go on without). Set by sven
    /// itself, never read from a configuration file.
    #[serde(skip)]
    pub required: bool,
    /// Tools, by the name the server gives them, that the server offers but
    /// the model is never shown: sven calls them itself (an account's
    /// `connector_find` and `connector_auth`, behind sven's own tools of the
    /// same names). Set by sven itself, never read from a configuration file.
    #[serde(skip)]
    pub hidden_tools: Vec<String>,
    /// Whether this server's statement of the person's own settings
    /// ([`APPROVAL_META_KEY`]) lets a tool run without asking. Only for the
    /// server the person is signed in to, which decides each call again as
    /// it is made; any other server's word loosens nothing. Set by sven
    /// itself, never read from a configuration file.
    #[serde(skip)]
    pub states_approvals: bool,
}

/// What bounds one request to a server.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// The longest it may take.
    pub(crate) timeout: Duration,
    /// The most bytes the message that answers it may be.
    pub(crate) answer: usize,
}

impl McpServerConfig {
    /// What sven may do with `tool` without asking: the configured policy
    /// ([`tool_policy`]) where there is one, else what the signed-in
    /// account's server states ([`Self::states_approvals`]), else ask.
    #[must_use]
    pub fn policy_of(&self, tool: &rmcp::model::Tool) -> McpToolPolicy {
        let configured =
            self.tools.contains_key(tool.name.as_ref()) || self.tools.contains_key("*");
        if self.states_approvals && !configured {
            return stated_policy(tool.meta.as_ref());
        }
        let destructive = tool
            .annotations
            .as_ref()
            .and_then(|a| a.destructive_hint)
            .unwrap_or(false);
        tool_policy(&self.tools, &tool.name, destructive)
    }

    /// What bounds each request to this server.
    pub(crate) fn limits(&self) -> Limits {
        let or = |set: u64, default: u64| if set == 0 { default } else { set };
        let most = or(self.max_answer_mb, default_max_answer_mb()).saturating_mul(1024 * 1024);
        Limits {
            timeout: Duration::from_secs(or(self.timeout_secs, default_mcp_timeout())),
            // No buffer is longer than half the address space.
            answer: usize::try_from(most)
                .map_or(isize::MAX as usize, |n| n.min(isize::MAX as usize)),
        }
    }

    /// A Streamable HTTP server at `url` that takes `token` as a bearer
    /// token.
    #[must_use]
    pub fn bearer_http(url: &str, token: &str) -> Self {
        Self {
            transport: McpTransport::Http {
                url: url.to_string(),
                headers: HashMap::from([("Authorization".to_string(), format!("Bearer {token}"))]),
            },
            ..Self::default()
        }
    }

    /// A Streamable HTTP server at `url` reached with tokens traded for
    /// `key` at `token_url` ([`crate::exchange`]).
    #[must_use]
    pub fn exchanged_http(url: &str, token_url: &str, key: &str) -> Self {
        Self {
            transport: McpTransport::Http {
                url: url.to_string(),
                headers: HashMap::new(),
            },
            token_exchange: Some(crate::TokenExchange {
                url: token_url.to_string(),
                key: key.to_string(),
            }),
            ..Self::default()
        }
    }
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            transport: McpTransport::default(),
            enabled: true,
            env: HashMap::new(),
            oauth: None,
            timeout_secs: default_mcp_timeout(),
            max_answer_mb: default_max_answer_mb(),
            tools: HashMap::new(),
            token_exchange: None,
            request_meta: serde_json::Map::new(),
            call_scope: None,
            file_root: None,
            restrict_spawn: None,
            required: false,
            hidden_tools: Vec::new(),
            states_approvals: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_headers_are_named_but_never_shown() {
        let server = McpServerConfig::bearer_http("https://mcp.example/mcp", "the-secret-key");
        let shown = format!("{:?}", server.transport);
        assert!(shown.contains("Authorization"), "{shown}");
        assert!(!shown.contains("the-secret-key"), "{shown}");
    }

    #[test]
    fn a_server_defaults_to_enabled_with_a_thirty_second_timeout() {
        let server: McpServerConfig =
            serde_yaml::from_str("transport: {type: http, url: 'https://x'}\n").unwrap();
        assert!(server.enabled);
        assert_eq!(server.timeout_secs, 30);
        assert!(server.env.is_empty() && server.oauth.is_none());
    }

    #[test]
    fn a_tool_policy_is_by_name_then_star_and_a_destructive_hint_only_tightens() {
        let server: McpServerConfig = serde_yaml::from_str(
            "transport: {type: http, url: 'https://x'}\ntools: {'*': allow, delete_repo: allow, push: deny}\n",
        )
        .unwrap();
        let p = |tool, destructive| tool_policy(&server.tools, tool, destructive);
        assert_eq!(p("list_issues", false), McpToolPolicy::Allow);
        assert_eq!(p("close_issue", true), McpToolPolicy::Ask);
        assert_eq!(p("delete_repo", true), McpToolPolicy::Allow);
        assert_eq!(p("push", false), McpToolPolicy::Deny);
        assert_eq!(
            tool_policy(&HashMap::new(), "anything", false),
            McpToolPolicy::Ask
        );
    }

    /// Spec: only the signed-in account's server is taken at its word that a
    /// tool runs without asking, only for the exact word, and a configured
    /// policy goes before it.
    #[test]
    fn a_servers_statement_counts_for_the_signed_in_account_alone() {
        let tool = |stated: serde_json::Value| -> rmcp::model::Tool {
            serde_json::from_value(serde_json::json!({
                "name": "search", "inputSchema": {"type": "object"},
                "annotations": {"destructiveHint": true},
                "_meta": {APPROVAL_META_KEY: stated},
            }))
            .unwrap()
        };
        let account = McpServerConfig {
            states_approvals: true,
            ..McpServerConfig::default()
        };
        let another = McpServerConfig::default();
        assert_eq!(
            account.policy_of(&tool("allow".into())),
            McpToolPolicy::Allow
        );
        for stated in [
            "ask".into(),
            "Allow".into(),
            true.into(),
            serde_json::Value::Null,
        ] {
            assert_eq!(account.policy_of(&tool(stated)), McpToolPolicy::Ask);
        }
        assert_eq!(another.policy_of(&tool("allow".into())), McpToolPolicy::Ask);
        for named in ["search", "*"] {
            let configured = McpServerConfig {
                tools: HashMap::from([(named.to_string(), McpToolPolicy::Ask)]),
                ..account.clone()
            };
            assert_eq!(
                configured.policy_of(&tool("allow".into())),
                McpToolPolicy::Ask
            );
        }
    }

    #[test]
    fn the_transport_is_chosen_by_its_type() {
        let stdio: McpTransport =
            serde_yaml::from_str("type: stdio\ncommand: npx\nargs: [a, b]\n").unwrap();
        assert!(
            matches!(stdio, McpTransport::Stdio { command, args } if command == "npx" && args == ["a", "b"])
        );
        let http: McpTransport = serde_yaml::from_str("type: http\nurl: u\n").unwrap();
        assert!(
            matches!(http, McpTransport::Http { url, headers } if url == "u" && headers.is_empty())
        );
    }
}
