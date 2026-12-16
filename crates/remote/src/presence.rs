// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for counting the people who really
// use an agent platform, for its clients. If your team needs expertise in
// presence leases and client telemetry then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The presence of the person at an interactive client (the CLI, an editor),
//! renewed with the server the client is signed in to
//! ([`sven_control::presence`]).
//!
//! One renewal goes out at once, then one every `renew_seconds` of the
//! server's last grant, each wait scattered by a fifth either way so that the
//! clients of many people never renew together; one request at a time,
//! never in a burst. The answers steer it: a `409` starts a new generation
//! (at once, three times in a row at most), a `429` waits its `Retry-After`,
//! a server without the endpoint (404, 405: an older one) or one that will
//! not take this key (401, 400) ends it for the run, and a failure to reach
//! the server waits the usual interval. It runs as a task of its own, so the
//! client never waits for it; ending it sends one `disconnect`, bounded in
//! time, so the server lets the lease go at once rather than at its expiry.
//!
//! Each client of a computer takes a free *slot* (`presence/<client>-<n>`,
//! locked while the process lives): the slot keeps the instance id and the
//! last generation, so the next client in that slot (a restart after a
//! crash) renews the same instance with a larger generation, which replaces
//! the dead process's lease at once instead of leaving it to expire.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sven_control::presence::{PresenceClient, PresenceGrant, PresenceRenewal};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

mod reader;
mod slot;

pub use reader::ActivityReader;
pub(crate) use slot::Slot;

/// The wait before the first renewal's answer says otherwise, and after a
/// renewal that failed to reach the server.
const DEFAULT_RENEW: Duration = Duration::from_secs(30);
/// The shortest and longest wait between renewals, whatever a server says.
const SHORTEST_RENEW: Duration = Duration::from_secs(5);
const LONGEST_RENEW: Duration = Duration::from_secs(600);
/// How many `409`s in a row start a new generation before the client gives up
/// for the run: another process holding the same instance would otherwise
/// trade refusals with this one for ever.
const MOST_OBSOLETE_IN_A_ROW: u32 = 3;
/// How long ending waits for the `disconnect` to be heard.
pub(crate) const DISCONNECT_WAIT: Duration = Duration::from_secs(3);

/// What the server made of a renewal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Granted(PresenceGrant),
    /// `409 obsolete_generation`: a newer connection of the instance holds it.
    Obsolete,
    /// `429`, with the `Retry-After` it gave.
    RateLimited(Duration),
    /// 404 or 405: a server without presence.
    Unsupported,
    /// A refusal retrying cannot change (401 `not_a_machine_key`, 400), by
    /// its code.
    Refused(String),
}

/// Where renewals go.
#[async_trait]
pub(crate) trait PresenceSink: Send + Sync {
    /// Posts `renewal`.
    ///
    /// # Errors
    ///
    /// The server could not be reached, or failed (5xx): worth trying again.
    async fn renew(&self, renewal: &PresenceRenewal) -> anyhow::Result<Answer>;
}

/// The instance a client renews as, and its generations.
pub(crate) trait Generations: Send {
    fn instance(&self) -> &str;
    /// The generation of the current connection.
    fn current(&self) -> u64;
    /// Starts a new connection: a larger generation, kept.
    fn next(&mut self) -> u64;
}

/// Renews the presence of `client` through `sink` until `stop` resolves,
/// then says it is gone if anything was granted. `used` is set by the client
/// whenever the person uses it and is reported, and cleared, with the next
/// renewal; `scatter` spreads each wait.
pub(crate) async fn renew_until(
    sink: &dyn PresenceSink,
    client: PresenceClient,
    generations: &mut dyn Generations,
    used: &AtomicBool,
    mut scatter: impl FnMut(Duration) -> Duration + Send,
    stop: oneshot::Receiver<()>,
) {
    let mut stop = stop;
    let mut wait = Duration::ZERO;
    let mut interval = DEFAULT_RENEW;
    let mut granted = false;
    let mut obsolete_in_a_row = 0;
    let mut failing = false;
    loop {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = &mut stop => break,
        }
        let activity = used.swap(false, Ordering::AcqRel);
        let renewal = PresenceRenewal {
            client,
            instance: generations.instance().to_string(),
            generation: generations.current(),
            activity,
            disconnect: false,
        };
        let answer = tokio::select! {
            answer = sink.renew(&renewal) => answer,
            _ = &mut stop => break,
        };
        if !matches!(answer, Ok(Answer::Granted(_))) && activity {
            // Not heard: said again with the next renewal.
            used.store(true, Ordering::Release);
        }
        if !matches!(answer, Ok(Answer::Obsolete)) {
            obsolete_in_a_row = 0;
        }
        match answer {
            Ok(Answer::Granted(grant)) => {
                granted = true;
                failing = false;
                interval =
                    Duration::from_secs(grant.renew_seconds).clamp(SHORTEST_RENEW, LONGEST_RENEW);
                wait = scatter(interval);
            }
            Ok(Answer::Obsolete) => {
                obsolete_in_a_row += 1;
                if obsolete_in_a_row > MOST_OBSOLETE_IN_A_ROW {
                    tracing::warn!("presence: another connection keeps taking this client's place; not reporting presence this run");
                    return;
                }
                generations.next();
                wait = Duration::ZERO;
            }
            Ok(Answer::RateLimited(after)) => {
                wait = scatter(after.clamp(SHORTEST_RENEW, LONGEST_RENEW));
            }
            Ok(Answer::Unsupported) => {
                tracing::info!("presence: the server takes no presence; not reporting it this run");
                return;
            }
            Ok(Answer::Refused(code)) => {
                tracing::info!("presence: the server refused this client's presence ({code}); not reporting it this run");
                return;
            }
            Err(e) => {
                // Said once while it lasts; the next renewal tries again.
                if failing {
                    tracing::debug!("presence renewal failed again: {e:#}");
                } else {
                    tracing::warn!("presence renewal failed, trying again in {interval:?}: {e:#}");
                }
                failing = true;
                wait = scatter(interval);
            }
        }
    }
    if granted {
        let goodbye = PresenceRenewal {
            client,
            instance: generations.instance().to_string(),
            generation: generations.current(),
            activity: false,
            disconnect: true,
        };
        match tokio::time::timeout(DISCONNECT_WAIT, sink.renew(&goodbye)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::debug!("presence: the disconnect was not heard: {e:#}"),
            Err(_) => tracing::debug!("presence: the disconnect took too long"),
        }
    }
}

/// A wait scattered by up to a fifth either way.
fn scattered(wait: Duration) -> Duration {
    use rand::Rng as _;
    wait.mul_f64(rand::thread_rng().gen_range(0.8..=1.2))
}

/// A running renewal. [`Presence::end`] says goodbye and waits for it;
/// dropping it stops the renewals without waiting.
pub struct Presence {
    used: Arc<AtomicBool>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl Presence {
    /// Set it whenever the person uses the client; the next renewal reports
    /// it as activity. Nothing else sets it: renewals, model calls and other
    /// background traffic are not the person's use.
    #[must_use]
    pub fn activity(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.used)
    }

    /// Stops renewing and tells the server the client is gone, waiting at
    /// most [`DISCONNECT_WAIT`] for it to hear that.
    pub async fn end(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(DISCONNECT_WAIT + Duration::from_secs(1), task).await;
        }
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// Starts renewing the presence of the person at `client`, with the key of
/// their computer in `login` (the saved sign-in). `None` when the client kind
/// reports no presence, or the renewals cannot be set up (said in the log):
/// a client without presence works as before.
pub fn start(
    kind: sven_control::presence::ClientKind,
    login: &crate::login::RemoteLogin,
) -> Option<Presence> {
    let client = kind.presence_client()?;
    let sink = match crate::client::RemoteClient::new(&login.control_url, &login.token) {
        Ok(sink) => sink,
        Err(e) => {
            tracing::warn!("presence: no client for the server: {e:#}");
            return None;
        }
    };
    let mut slot = Slot::claim(
        sven_roots::state_dir()
            .map(|dir| dir.join("sven").join("presence"))
            .as_deref(),
        client,
    );
    let used = Arc::new(AtomicBool::new(false));
    let (stop, stopped) = oneshot::channel();
    let flag = Arc::clone(&used);
    let task = tokio::spawn(async move {
        renew_until(&sink, client, &mut slot, &flag, scattered, stopped).await;
    });
    Some(Presence {
        used,
        stop: Some(stop),
        task: Some(task),
    })
}

/// [`start`] with this computer's saved sign-in (`sven auth login`); none
/// without one, or for a kind that reports no presence. A client run with
/// only a model provider's key holds no computer key, and reports nothing.
pub fn start_signed_in(kind: sven_control::presence::ClientKind) -> Option<Presence> {
    kind.presence_client()?;
    match crate::login::load() {
        Ok(Some(login)) => start(kind, &login),
        Ok(None) => None,
        Err(e) => {
            tracing::debug!("presence: the saved sign-in cannot be read: {e:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests;
