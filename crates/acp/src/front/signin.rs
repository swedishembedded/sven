// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Signing in through the front: sven's own sign-in (authorization code
//! with PKCE, or a pasted code), with the client as the person's browser and
//! keyboard. The verifier, the code exchange and the key never leave this
//! process; the client only opens a link and, when asked, hands over the code
//! the person pasted.

use agent_client_protocol::Meta;
use futures::future::LocalBoxFuture;
use sven_remote::login::Terminal;
use sven_remote::{HostLink, RemoteLogin};
use tokio::sync::{mpsc, oneshot};

use super::{ext, ToClient};

/// The ACP auth method id of sven's sign-in.
pub const SIGN_IN_METHOD: &str = "sven";
/// Notification: open this link in the person's browser (`{url}`).
pub const AUTH_OPEN_METHOD: &str = "sven/auth/open";
/// Notification: a line of the sign-in for the person (`{text}`).
pub const AUTH_MESSAGE_METHOD: &str = "sven/auth/message";
/// Request: the code the person pasted (answers `{code}`).
pub const AUTH_CODE_METHOD: &str = "sven/auth/code";

/// Starts a host with a fresh sign-in.
pub type StartHost = Box<dyn Fn(RemoteLogin) -> LocalBoxFuture<'static, anyhow::Result<HostLink>>>;

/// Keeps a fresh sign-in where the next start finds it.
pub type StoreLogin = Box<dyn Fn(&RemoteLogin) -> anyhow::Result<()>>;

/// Where a host several clients share is in starting, for a client that
/// joins before it runs: sven is signed in and the host is connecting to its
/// server, which may take a while (or fail) and must not keep the client
/// waiting for its hello.
#[derive(Clone)]
pub enum HostProgress {
    /// No host is starting: a client signs in to start one.
    Idle,
    /// The host is connecting to its server.
    Starting,
    /// The host runs; a client that joined while it started uses it.
    Started(Box<HostLink>),
    /// The host did not start, for this reason.
    Failed(String),
    /// The server refused the saved sign-in (revoked, expired, or another
    /// server's): the person signs in again, for this reason.
    Refused(String),
}

/// How the front signs in when sven is not signed in yet.
pub struct SignIn {
    /// The server signed in to when the client names none.
    pub default_server: String,
    /// What the server calls this machine.
    pub machine_name: String,
    pub start: StartHost,
    /// Where the sign-in is kept: sven's own sign-in file, as `sven auth
    /// login` keeps it ([`SignIn::saved`]).
    pub store: StoreLogin,
    /// A host another client already signed in and started, which this one
    /// joins instead of signing in again (a host several clients share).
    pub running: Option<Box<dyn Fn() -> Option<HostLink>>>,
    /// How a shared host started with a saved sign-in is getting on, for a
    /// client that joins before it runs.
    pub progress: Option<tokio::sync::watch::Receiver<HostProgress>>,
    /// Stops the process this front serves for, for every client, when this
    /// client has no host of its own to stop: a shared host that never
    /// signed in, or one another client started. Without it, a stop with no
    /// host is refused as signed out.
    pub stop: Option<Box<dyn Fn()>>,
}

impl SignIn {
    /// Keeps the sign-in as `sven auth login` does.
    pub fn saved() -> StoreLogin {
        Box::new(|login| sven_remote::login::save(login).map(drop))
    }
}

impl SignIn {
    /// Signs in (the client's `authenticate` `_meta` may name `server`, and
    /// `paste: true` where its browser cannot reach this machine, as from a
    /// container), saves the sign-in as `sven auth login` does, and starts
    /// the host.
    pub(crate) async fn run(
        &self,
        meta: Option<&Meta>,
        to_client: &mpsc::UnboundedSender<ToClient>,
    ) -> anyhow::Result<HostLink> {
        let field = |name: &str| meta.and_then(|m| m.get(name));
        let server = field("server")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&self.default_server)
            .to_string();
        let paste = field("paste")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let mut terminal = ClientTerminal {
            paste,
            to_client: to_client.clone(),
        };
        let say_to = to_client.clone();
        let login = sven_remote::login::sign_in_with(
            &server,
            &self.machine_name,
            move |line| {
                let _ = say_to.send(ToClient::Ext(ext(
                    AUTH_MESSAGE_METHOD,
                    &serde_json::json!({ "text": line }),
                )));
            },
            &mut terminal,
            sven_remote::login::SignInOptions::sven(),
            std::future::pending::<()>(),
            |login| (self.store)(login),
        )
        .await?;
        (self.start)(login).await
    }
}

/// The client as the person's browser and keyboard.
struct ClientTerminal {
    paste: bool,
    to_client: mpsc::UnboundedSender<ToClient>,
}

#[async_trait::async_trait(?Send)]
impl Terminal for ClientTerminal {
    fn prefers_paste(&self) -> bool {
        self.paste
    }

    fn open_browser(&self, url: &str) -> bool {
        self.to_client
            .send(ToClient::Ext(ext(
                AUTH_OPEN_METHOD,
                &serde_json::json!({ "url": url, "paste": self.paste }),
            )))
            .is_ok()
    }

    fn show_link(&self, url: &str) {
        // A link to open and come back from with a code.
        let _ = self.to_client.send(ToClient::Ext(ext(
            AUTH_OPEN_METHOD,
            &serde_json::json!({ "url": url, "paste": true }),
        )));
    }

    async fn read_code(&mut self) -> anyhow::Result<String> {
        let (reply, answer) = oneshot::channel();
        self.to_client
            .send(ToClient::Request {
                method: AUTH_CODE_METHOD,
                params: serde_json::json!({}),
                reply,
            })
            .map_err(|_| anyhow::anyhow!("the client went away"))?;
        let answer = answer
            .await
            .map_err(|_| anyhow::anyhow!("the client went away"))??;
        answer
            .get("code")
            .and_then(serde_json::Value::as_str)
            .map(|code| code.trim().to_string())
            .filter(|code| !code.is_empty())
            .ok_or_else(|| anyhow::anyhow!("no code was given"))
    }
}
