// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent ask a person
// to connect a tool server without the agent ever acting for them, for its
// clients. If your team needs expertise in consent flows for MCP connectors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Asking the person to connect an MCP server: the seam an agent's
//! `connector_find` and `connector_auth` tools stand on.
//!
//! A [`ConnectorProvider`] finds servers by what the model typed and
//! connects one only after the person said yes through a [`PersonPrompt`]:
//! nothing is added, registered or opened before [`PromptAnswer::Accept`].
//! [`LocalProvider`] connects from this machine (sven's own configuration
//! and credential store); [`AccountProvider`] connects through the account
//! the session is signed in to, which keeps the credential.

mod account;
mod local;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

pub use account::{AccountCalls, AccountProvider, ManagerCalls, AUTH_TOOL, FIND_TOOL};
pub use local::{AddressRule, LocalProvider, LocalSettings};

use crate::callback::CALLBACK_TIMEOUT;
use crate::manager::McpManager;

/// How a server was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Sven's own list of verified services.
    Catalogue,
    /// The person's account already knows it.
    Account,
    /// Already in this machine's configuration.
    Configured,
    /// Found at an address the model gave.
    Discovered,
}

/// How a server signs a person in, as far as sven could tell without
/// signing in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInKind {
    /// OAuth, on the page of this authorization host.
    OAuth { host: String },
    /// No sign-in.
    None,
    /// A key or token the person pastes in.
    Key,
    /// Not known.
    Unknown,
}

/// Whether a server can be used now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Connected; its tools are named `tool_prefix` then the tool.
    Connected { tool_prefix: String },
    /// Can be connected with the person's consent.
    Available,
    /// Cannot be connected from here, and why.
    Unavailable { why: String },
}

/// A server a query found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorCandidate {
    /// What names it to [`ConnectorProvider::connect`]; opaque to the model.
    pub reference: String,
    /// From the catalogue or the host, never from the model.
    pub name: String,
    pub url: String,
    pub source: Source,
    pub sign_in: SignInKind,
    pub status: Status,
}

/// How a request to connect ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectOutcome {
    Connected {
        name: String,
        tool_prefix: String,
        tools: usize,
    },
    Declined,
    Expired,
    Unavailable {
        why: String,
    },
}

/// Where a connection goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// The signed-in account, at this origin.
    Account { origin: String },
    /// This machine: the server is written to this configuration file.
    ThisMachine { config_file: PathBuf },
}

/// What the person is asked. Typed: the sentence is composed where it is
/// shown, so no model text can stand in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectPrompt {
    /// The name it was found under.
    pub service: String,
    /// The MCP server's host: the primary fact.
    pub host: String,
    /// The host of the sign-in page, when known.
    pub sign_in_host: Option<String>,
    pub destination: Destination,
    /// A page to open to decide (account mode).
    pub link: Option<String>,
}

/// What the person answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAnswer {
    Accept,
    Decline,
    /// There is nobody to ask.
    NoOne,
}

/// Asks the person; implemented by the surface that has one.
#[async_trait]
pub trait PersonPrompt: Send + Sync {
    async fn ask(&self, prompt: ConnectPrompt) -> PromptAnswer;

    /// Asks the person, whose browser is on another machine, to sign in on
    /// the page `link` and paste the address it ends on. `None` when they do
    /// not (or there is nobody). The question stays open until it is
    /// answered or this future is dropped: a sign-in that finishes some other
    /// way withdraws it that way.
    async fn paste_address(&self, _link: &str) -> Option<String> {
        None
    }
}

/// Finds servers and connects one with the person's consent.
#[async_trait]
pub trait ConnectorProvider: Send + Sync {
    /// Servers matching `query` (a name, a host or an https address).
    async fn find(&self, query: &str) -> anyhow::Result<Vec<ConnectorCandidate>>;

    /// Asks the person through `person`, then sees the connection through.
    /// Nothing is added, registered or opened before `Accept`.
    async fn connect(
        &self,
        reference: &str,
        person: &dyn PersonPrompt,
    ) -> anyhow::Result<ConnectOutcome>;
}

/// The name for the server at `url` in the configuration (its tools are
/// named `<name>-<tool>`): the host's first label after a leading
/// `mcp`, `api` or `www`, lower case, `[a-z0-9-]`, at most 24 characters.
/// Taken by another URL in `configured` (`(name, url)` pairs): `-2` to `-9`;
/// none free: `None`. Never from the model.
#[must_use]
pub fn server_name_for(url: &str, configured: &[(String, String)]) -> Option<String> {
    const MAX: usize = 24;
    let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    let is_address = host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[');
    let label = if is_address {
        host.clone()
    } else {
        let mut labels = host.split('.').filter(|l| !l.is_empty());
        let first = labels.next()?;
        match (matches!(first, "mcp" | "api" | "www"), labels.next()) {
            (true, Some(next)) => next.to_owned(),
            _ => first.to_owned(),
        }
    };
    let cleaned: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let base: String = cleaned.trim_matches('-').chars().take(MAX).collect();
    let base = if base.is_empty() {
        "mcp".to_owned()
    } else {
        base
    };
    let taken = |name: &str| configured.iter().any(|(n, u)| n == name && u != url);
    if !taken(&base) {
        return Some(base);
    }
    (2..=9).find_map(|n| {
        let suffix = format!("-{n}");
        let kept: String = base.chars().take(MAX - suffix.len()).collect();
        let name = format!("{kept}{suffix}");
        (!taken(&name)).then_some(name)
    })
}

/// Why [`add_local`] stopped.
#[derive(Debug)]
pub enum AddLocalError {
    /// The server was not written to the configuration; nothing changed.
    NotAdded(anyhow::Error),
    /// It is in the configuration but did not connect.
    NotConnected(anyhow::Error),
}

/// Adds server `name` described by `entry` to the configuration file `file`
/// and sees it through to a connection: the one "add here" flow of `/mcp add`
/// and of an agent's request. A server that asks for a sign-in starts it at
/// once (its link reaches the frontend as the manager's own event). The
/// number of tools it offers.
///
/// # Errors
///
/// [`AddLocalError`] says whether the configuration was changed.
pub async fn add_local(
    manager: &Arc<McpManager>,
    file: &Path,
    name: &str,
    entry: serde_yaml::Value,
) -> Result<usize, AddLocalError> {
    let config: crate::McpServerConfig = serde_yaml::from_value(entry.clone()).map_err(|e| {
        AddLocalError::NotAdded(anyhow::anyhow!("not a valid MCP server entry: {e}"))
    })?;
    crate::config_edit::add_to(file, name, entry).map_err(AddLocalError::NotAdded)?;
    // The first connection attempt's failure is read from the status below.
    let _ = manager.add_server(name, config).await;
    manager
        .wait_connected(name, CALLBACK_TIMEOUT + std::time::Duration::from_secs(30))
        .await
        .map_err(AddLocalError::NotConnected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, u)| ((*n).to_owned(), (*u).to_owned()))
            .collect()
    }

    /// Spec: a server's name comes from its host, is a valid tool prefix,
    /// and never takes another server's name.
    #[test]
    fn a_server_is_named_from_its_host_and_never_takes_anothers_name() {
        let name = |url: &str, taken: &[(&str, &str)]| server_name_for(url, &configured(taken));
        assert_eq!(
            name("https://mcp.Example.com/mcp", &[]).as_deref(),
            Some("example")
        );
        assert_eq!(
            name("https://api.githubcopilot.com/mcp/", &[]).as_deref(),
            Some("githubcopilot")
        );
        assert_eq!(
            name("https://linear.app/mcp", &[]).as_deref(),
            Some("linear")
        );
        assert_eq!(name("https://api/", &[]).as_deref(), Some("api"));
        assert_eq!(
            name("http://127.0.0.1:9/mcp", &[]).as_deref(),
            Some("127-0-0-1")
        );
        assert_eq!(
            name("https://averyveryverylonghostnameindeed.example/", &[]).as_deref(),
            Some("averyveryverylonghostnam")
        );
        // Taken by another URL: a numbered name; the same URL keeps its own.
        let taken = [("example", "https://example.com/other")];
        assert_eq!(
            name("https://mcp.example.com/mcp", &taken).as_deref(),
            Some("example-2")
        );
        let same = [("example", "https://mcp.example.com/mcp")];
        assert_eq!(
            name("https://mcp.example.com/mcp", &same).as_deref(),
            Some("example")
        );
        let all: Vec<(String, String)> = std::iter::once("example".to_owned())
            .chain((2..=9).map(|n| format!("example-{n}")))
            .map(|n| (n, "https://other.example/".to_owned()))
            .collect();
        assert_eq!(server_name_for("https://mcp.example.com/mcp", &all), None);
    }
}
