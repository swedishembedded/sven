// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent ask a person
// to connect a tool server without the agent ever acting for them, for its
// clients. If your team needs expertise in consent flows for MCP connectors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Connecting from this machine: sven finds the server by an address
//! (reading how it signs in, which registers nothing), asks the person, and
//! only then adds it to its own configuration and signs in, as `/mcp add
//! --local` does. A credential it obtains is kept in sven's own store.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use tracing::warn;
use url::Url;

use super::{
    add_local, server_name_for, AddLocalError, ConnectOutcome, ConnectPrompt, ConnectorCandidate,
    ConnectorProvider, Destination, PersonPrompt, PromptAnswer, SignInKind, Source, Status,
};
use crate::auth::{self, Discovery};
use crate::callback::DEFAULT_REDIRECT_URI;
use crate::config::McpOAuthConfig;
use crate::health::ServerStatus;
use crate::manager::McpManager;

/// Decides whether sven may send a request to an address at all.
pub type AddressRule = fn(&Url) -> Result<(), String>;

/// At most this many servers answer one query.
const MAX_FOUND: usize = 8;
/// A server that does not answer discovery in this time is not found.
const DISCOVERY_WITHIN: Duration = Duration::from_secs(20);
/// How often the server's status is read for the sign-in page's address.
const LINK_POLL: Duration = Duration::from_millis(100);
/// How long a pasted address is given to sign in before the person is asked
/// to paste again.
const PASTE_GRACE: Duration = Duration::from_millis(300);
/// Where a bare host keeps its MCP endpoint, in the order tried.
const ENDPOINT_PATHS: [&str; 3] = ["/mcp", "/api/mcp", "/"];

/// An https address on the public internet, which is all an agent's request
/// reaches: a name that resolves privately is stopped by `rmcp`'s resolver
/// during discovery, an address written as a number here.
fn public_https(url: &Url) -> Result<(), String> {
    if url.scheme() != "https" {
        return Err("only https addresses can be connected".to_owned());
    }
    if url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() {
        return Err(
            "an address with a query, a fragment or credentials cannot be connected".to_owned(),
        );
    }
    sven_http::public_net::refuse_literal(url)
}

/// How a [`LocalProvider`] differs from the production one. A deployment
/// that needs another rule or a fixed sign-in callback, and the tests that
/// reach a loopback stand-in, set it.
#[derive(Clone)]
pub struct LocalSettings {
    pub address_rule: AddressRule,
    /// Where servers are written; the user's configuration file when `None`.
    pub config_file: Option<PathBuf>,
    /// The new server's sign-in settings (its callback, for one).
    pub oauth: Option<McpOAuthConfig>,
    /// Whether the person is also asked to paste the address their browser
    /// ended on, because it is probably on another machine (in a container,
    /// or over SSH) and cannot come back to sven on its own.
    pub offer_paste: bool,
}

impl Default for LocalSettings {
    fn default() -> Self {
        Self {
            address_rule: public_https,
            config_file: None,
            oauth: None,
            offer_paste: crate::callback::browser_may_be_elsewhere(),
        }
    }
}

/// Finds and connects servers on this machine, behind the person's consent.
pub struct LocalProvider {
    manager: Arc<McpManager>,
    settings: LocalSettings,
}

impl LocalProvider {
    /// The production provider: https addresses on the public internet only,
    /// written to the user's configuration file.
    #[must_use]
    pub fn new(manager: Arc<McpManager>) -> Self {
        Self::with_settings(manager, LocalSettings::default())
    }

    /// A provider with another address rule.
    #[must_use]
    pub fn with_address_rule(manager: Arc<McpManager>, address_rule: AddressRule) -> Self {
        Self::with_settings(
            manager,
            LocalSettings {
                address_rule,
                ..LocalSettings::default()
            },
        )
    }

    #[must_use]
    pub fn with_settings(manager: Arc<McpManager>, settings: LocalSettings) -> Self {
        Self { manager, settings }
    }

    fn config_file(&self) -> anyhow::Result<PathBuf> {
        match &self.settings.config_file {
            Some(file) => Ok(file.clone()),
            None => crate::config_edit::config_file(sven_config::scope::Scope::User),
        }
    }

    fn checked(&self, address: &str) -> Result<Url, String> {
        let url = Url::parse(address).map_err(|e| format!("{address} is not an address: {e}"))?;
        (self.settings.address_rule)(&url)?;
        Ok(url)
    }

    async fn discover(url: &Url) -> Option<Discovery> {
        tokio::time::timeout(DISCOVERY_WITHIN, auth::discover(url.as_str()))
            .await
            .ok()?
            .ok()
    }

    /// A configured server whose name or address contains `needle`.
    async fn configured_matching(&self, needle: &str) -> Vec<ConnectorCandidate> {
        let needle = needle.to_ascii_lowercase();
        let statuses = self.manager.server_statuses().await;
        let mut found = Vec::new();
        for (name, url) in self.manager.http_servers().await {
            if !name.to_ascii_lowercase().contains(&needle)
                && !url.to_ascii_lowercase().contains(&needle)
            {
                continue;
            }
            let status = match statuses.iter().find(|s| s.name == name).map(|s| &s.status) {
                Some(ServerStatus::Connected) => Status::Connected {
                    tool_prefix: format!("{name}-"),
                },
                Some(ServerStatus::Failed { error }) => Status::Unavailable { why: error.clone() },
                _ => Status::Available,
            };
            found.push(ConnectorCandidate {
                reference: url.clone(),
                name,
                url,
                source: Source::Configured,
                sign_in: SignInKind::Unknown,
                status,
            });
        }
        found
    }

    fn candidate(url: &Url, found: Option<&Discovery>, name: &str) -> ConnectorCandidate {
        let sign_in = match found.and_then(Discovery::authorization_host) {
            Some(host) => SignInKind::OAuth {
                host: host.to_owned(),
            },
            None => SignInKind::Unknown,
        };
        let status = match found {
            Some(d)
                if d.authorization_host().is_some()
                    && !d.can_register(&McpOAuthConfig::default()) =>
            {
                Status::Unavailable {
                    why: auth::own_app_needed(name, url.as_str(), DEFAULT_REDIRECT_URI),
                }
            }
            _ => Status::Available,
        };
        ConnectorCandidate {
            reference: url.to_string(),
            name: url.host_str().unwrap_or(name).to_owned(),
            url: url.to_string(),
            source: Source::Discovered,
            sign_in,
            status,
        }
    }
}

/// A bare host: letters, digits, dots and dashes, with a dot.
fn is_bare_host(query: &str) -> bool {
    query.contains('.')
        && query
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[async_trait]
impl ConnectorProvider for LocalProvider {
    async fn find(&self, query: &str) -> anyhow::Result<Vec<ConnectorCandidate>> {
        let query = query.trim();
        anyhow::ensure!(!query.is_empty(), "the query is empty");
        let mut found = self.configured_matching(query).await;
        let reachable = if query.contains("://") {
            let url = self.checked(query).map_err(anyhow::Error::msg)?;
            let discovery = Self::discover(&url).await;
            vec![Self::candidate(&url, discovery.as_ref(), query)]
        } else if is_bare_host(query) {
            let mut first = None;
            for path in ENDPOINT_PATHS {
                let Ok(url) = self.checked(&format!("https://{query}{path}")) else {
                    continue;
                };
                if let Some(discovery) = Self::discover(&url).await {
                    first = Some(Self::candidate(&url, Some(&discovery), query));
                    break;
                }
            }
            first.into_iter().collect()
        } else if found.is_empty() {
            anyhow::bail!(
                "this sven connects a server by its address: give an https address or a host \
                 (for example mcp.example.com), not a name"
            );
        } else {
            Vec::new()
        };
        for candidate in reachable {
            if !found.iter().any(|c| c.url == candidate.url) {
                found.push(candidate);
            }
        }
        found.truncate(MAX_FOUND);
        Ok(found)
    }

    async fn connect(
        &self,
        reference: &str,
        person: &dyn PersonPrompt,
    ) -> anyhow::Result<ConnectOutcome> {
        let unavailable = |why: String| Ok(ConnectOutcome::Unavailable { why });
        let url = match self.checked(reference) {
            Ok(url) => url,
            Err(why) => return unavailable(why),
        };
        let servers = self.manager.http_servers().await;
        let existing = servers
            .iter()
            .find(|(_, u)| same_address(u, url.as_str()))
            .map(|(name, _)| name.clone());
        if let Some(name) = &existing {
            let status = self.manager.server_statuses().await;
            if status
                .iter()
                .any(|s| &s.name == name && s.status.is_connected())
            {
                return Ok(ConnectOutcome::Connected {
                    tool_prefix: format!("{name}-"),
                    tools: self.manager.tool_count(name).await,
                    name: name.clone(),
                });
            }
        }
        if !self.manager.allows_interactive_sign_in() {
            return unavailable(
                "authentication_required: nobody can sign in here; run `sven mcp add --local <name> <url>` at a terminal"
                    .to_owned(),
            );
        }
        let name = match &existing {
            Some(name) => name.clone(),
            None => match server_name_for(url.as_str(), &servers) {
                Some(name) => name,
                None => return unavailable("every server name for this host is taken".to_owned()),
            },
        };
        let discovery = Self::discover(&url).await;
        // As `sign_in` decides: a server nobody can register at needs a
        // client of one's own, which an agent's request has none of.
        let oauth = self.settings.oauth.clone().unwrap_or_default();
        let needs_own_app = discovery
            .as_ref()
            .is_some_and(|d| d.authorization_host().is_some() && !d.can_register(&oauth));
        if needs_own_app && oauth.client_id.is_none() {
            return unavailable(auth::own_app_needed(
                &name,
                url.as_str(),
                DEFAULT_REDIRECT_URI,
            ));
        }
        let config_file = self.config_file()?;
        let answer = person
            .ask(ConnectPrompt {
                service: url.host_str().unwrap_or(&name).to_owned(),
                host: url.host_str().unwrap_or_default().to_owned(),
                sign_in_host: discovery
                    .as_ref()
                    .and_then(Discovery::authorization_host)
                    .map(str::to_owned),
                destination: Destination::ThisMachine {
                    config_file: config_file.clone(),
                },
                link: None,
            })
            .await;
        match answer {
            PromptAnswer::Decline => return Ok(ConnectOutcome::Declined),
            PromptAnswer::NoOne => {
                return unavailable(
                    "authentication_required: nobody is here to approve; \
                     run `sven mcp add --local <name> <url>` at a terminal"
                        .to_owned(),
                )
            }
            PromptAnswer::Accept => {}
        }
        let connected = match existing {
            Some(_) => {
                self.pasting_meanwhile(&name, person, self.reconnect(&name))
                    .await
            }
            None => {
                self.pasting_meanwhile(&name, person, self.add(&config_file, &name, &url))
                    .await?
            }
        };
        match connected {
            Ok(tools) => Ok(ConnectOutcome::Connected {
                tool_prefix: format!("{name}-"),
                tools,
                name,
            }),
            Err(error) => {
                let added = !servers.iter().any(|(n, _)| *n == name);
                if added {
                    self.roll_back(&config_file, &name).await;
                }
                unavailable(format!(
                    "{error:#}. If your browser is on another machine, run \
                     `sven mcp add --local {name} {url}` there, then `sven mcp auth {name}` and \
                     paste the address it shows back"
                ))
            }
        }
    }
}

impl LocalProvider {
    /// Writes the server and signs in; the error is why it did not connect.
    /// `Err` of the outer result: the entry could not be built or written.
    async fn add(
        &self,
        file: &std::path::Path,
        name: &str,
        url: &Url,
    ) -> anyhow::Result<anyhow::Result<usize>> {
        let mut entry = crate::config_edit::server_entry(&[url.to_string()], &[], &[], false, None)
            .context("the server's configuration entry")?;
        if let (Some(oauth), Some(entry)) = (&self.settings.oauth, entry.as_mapping_mut()) {
            entry.insert("oauth".into(), serde_yaml::to_value(oauth)?);
        }
        match add_local(&self.manager, file, name, entry).await {
            Ok(tools) => Ok(Ok(tools)),
            Err(AddLocalError::NotConnected(e)) => Ok(Err(e)),
            Err(AddLocalError::NotAdded(e)) => Err(e),
        }
    }

    /// Connects a server already configured, signing in if it asks.
    async fn reconnect(&self, name: &str) -> anyhow::Result<usize> {
        let _ = self.manager.connect(name).await;
        self.manager
            .wait_connected(
                name,
                crate::callback::CALLBACK_TIMEOUT + Duration::from_secs(30),
            )
            .await
    }

    /// Runs `work` (a sign-in the person does in a browser), and, where that
    /// browser is probably elsewhere, asks the person to paste the address it
    /// ends on once the sign-in page is shown. The question is dropped, which
    /// withdraws it, when `work` ends.
    async fn pasting_meanwhile<T>(
        &self,
        name: &str,
        person: &dyn PersonPrompt,
        work: impl std::future::Future<Output = T>,
    ) -> T {
        if !self.settings.offer_paste {
            return work.await;
        }
        let pasted = self.manager.offer_pasted_address(name);
        let mut work = std::pin::pin!(work);
        let mut paste = std::pin::pin!(self.paste_loop(name, &pasted, person));
        let mut asking = true;
        loop {
            tokio::select! {
                result = &mut work => return result,
                () = &mut paste, if asking => asking = false,
            }
        }
    }

    /// Asks the person to paste until they will not. A pasted address that is
    /// not of this sign-in signs in nothing, so the person is asked again.
    async fn paste_loop(
        &self,
        name: &str,
        pasted: &tokio::sync::mpsc::Sender<String>,
        person: &dyn PersonPrompt,
    ) {
        let link = loop {
            let statuses = self.manager.server_statuses().await;
            let shown = statuses.iter().find_map(|s| match &s.status {
                ServerStatus::NeedsAuth { auth_url } if s.name == name && !auth_url.is_empty() => {
                    Some(auth_url.clone())
                }
                _ => None,
            });
            if let Some(link) = shown {
                break link;
            }
            tokio::time::sleep(LINK_POLL).await;
        };
        while let Some(address) = person.paste_address(&link).await {
            if pasted.send(address).await.is_err() {
                return;
            }
            tokio::time::sleep(PASTE_GRACE).await;
        }
    }

    /// Takes back an attempt that did not connect, so it leaves no entry,
    /// no server and no credential.
    async fn roll_back(&self, file: &std::path::Path, name: &str) {
        if let Err(e) = self.manager.sign_out(name).await {
            warn!(server = %name, error = %format!("{e:#}"), "could not forget the sign-in of a connection that failed");
        }
        self.manager.remove_server(name).await;
        if let Err(e) = crate::config_edit::remove_from(file, name) {
            warn!(server = %name, error = %format!("{e:#}"), "could not remove a server that failed to connect");
        }
    }
}

/// Whether two addresses name the same server (a trailing slash apart).
fn same_address(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}
