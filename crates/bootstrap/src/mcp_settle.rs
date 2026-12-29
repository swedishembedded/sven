// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent session
// without waiting on the services it talks to for its clients. If your team
// needs expertise in agent session start-up then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The tool servers of a session that discloses its tools on request: the
//! session starts without them, and what needs them waits here.
//!
//! The servers connect in parallel from the start of the manager, each held
//! to the same bound. The discovery tool waits on [`ServersSettled::wait`]
//! before it answers, so its answer is made from the tools there are at that
//! time. A server that misses the bound is dropped from the wait; its tools
//! join when it answers.
//!
//! The wait is also run once in the background of every barrier, so the
//! tools a late server's guidance names join the session when the servers
//! answer, whether or not the model ever asks for a tool. That task belongs
//! to the barrier: it ends with the session that holds it.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use sven_mcp_client::{McpManager, McpServerConfig};
use sven_tool_api::Tool;
use sven_tool_registry::ToolRegistry;
use sven_turn::server_instructions::SharedServerInstructions;
use tokio::sync::watch;

use crate::registry::{guided_tools, Served};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a [`SettledProbe`] knows of the barrier it follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Progress {
    /// A barrier reports to the probe.
    followed: bool,
    /// Every server answered and the tools and preloads are in the registry.
    settled: bool,
    /// The barrier is gone: its session ended, and its background task with it.
    ended: bool,
}

/// What a barrier tells whoever watches it, shared by clones: a surface or a
/// test that needs to know when the servers' tools have joined, or that the
/// barrier ended with its session, without polling or sleeping.
///
/// It follows the first barrier it is given to; a rebuilt session's later
/// barriers do not report to it.
#[derive(Clone, Default)]
pub struct SettledProbe(Arc<watch::Sender<Progress>>);

impl std::fmt::Debug for SettledProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SettledProbe")
            .field(&*self.0.borrow())
            .finish()
    }
}

impl SettledProbe {
    /// Returns `true` once every server answered and their tools joined the
    /// registry, at once if that is so already (also after the barrier
    /// ended); `false` when the barrier ended without that.
    pub async fn settled(&self) -> bool {
        self.seen(|progress| progress.settled || progress.ended)
            .await
            .settled
    }

    /// Returns once the barrier is gone, which it is only when its session is
    /// gone and no task of it is left; at once if that is so already.
    pub async fn ended(&self) {
        self.seen(|progress| progress.ended).await;
    }

    async fn seen(&self, until: impl Fn(&Progress) -> bool) -> Progress {
        let mut watching = self.0.subscribe();
        // The sender lives as long as this probe, so the wait cannot fail.
        watching
            .wait_for(until)
            .await
            .map_or_else(|_| Progress::default(), |progress| *progress)
    }

    /// Makes the probe follow a barrier, unless it follows one already.
    /// Returns whether it does.
    fn follow(&self) -> bool {
        self.0.send_if_modified(|progress| {
            let free = !progress.followed;
            progress.followed = true;
            free
        })
    }

    fn settle(&self) {
        self.0.send_modify(|progress| progress.settled = true);
    }

    fn end(&self) {
        self.0.send_modify(|progress| progress.ended = true);
    }
}

/// A task that is aborted when its owner goes.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The barrier "every tool server answered, or the bound passed".
///
/// The handle the session holds (through its discovery tool). What it waits
/// on is shared with the background task, which holds that and never the
/// handle: dropping the handle with the session aborts the task.
pub struct ServersSettled {
    barrier: Arc<Barrier>,
    /// What runs after the background settle, until [`Self::bind`] starts it.
    after: Mutex<Option<BoxFuture<'static, ()>>>,
    /// The task that settles in the background; ended with this handle.
    background: OnceLock<AbortOnDrop>,
}

struct Barrier {
    manager: Arc<McpManager>,
    servers: HashMap<String, McpServerConfig>,
    bound: Duration,
    /// The registry the servers' tools are put into when the wait ends, so
    /// whoever waited finds them there. Held weakly: the registry holds the
    /// discovery tool, which holds the handle.
    registry: OnceLock<Weak<ToolRegistry>>,
    /// The configured preload (`tools.preload`): names of tools that may be
    /// the servers', so they could not be preloaded at the start.
    preload: OnceLock<Vec<String>>,
    /// Every server answered: nothing is left to wait for.
    settled: AtomicBool,
    probe: SettledProbe,
    /// Whether the probe follows this barrier.
    followed: bool,
}

impl Drop for Barrier {
    fn drop(&mut self) {
        if self.followed {
            self.probe.end();
        }
    }
}

impl ServersSettled {
    /// A barrier on the servers of `manager`, bound by `bound_ms`, that
    /// tells `probe` how it goes.
    pub(crate) fn new(
        manager: Arc<McpManager>,
        servers: &HashMap<String, McpServerConfig>,
        bound_ms: u64,
        probe: SettledProbe,
    ) -> Arc<Self> {
        let followed = probe.follow();
        Arc::new(Self {
            barrier: Arc::new(Barrier {
                manager,
                servers: servers.clone(),
                bound: Duration::from_millis(bound_ms),
                registry: OnceLock::new(),
                preload: OnceLock::new(),
                settled: AtomicBool::new(false),
                probe,
                followed,
            }),
            after: Mutex::new(None),
            background: OnceLock::new(),
        })
    }

    /// Has `after` run once the background settle ended (see
    /// [`Self::bind`]).
    pub(crate) fn then(&self, after: impl Future<Output = ()> + Send + 'static) {
        *self.after.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::pin(after));
    }

    /// Names the registry that takes the tools of the servers when they
    /// have answered, and starts settling in the background, so the tools a
    /// late server's guidance names join the session when the servers
    /// answer, whether or not anyone asks. The task ends with this handle,
    /// so it ends with the session. It starts here, not earlier, so that
    /// what it finds has a registry to go to.
    /// `preload` names the tools to start with loaded, of which those of
    /// the servers are added then, and after them the tools that the
    /// servers' guidance names.
    pub(crate) fn bind(&self, registry: &Arc<ToolRegistry>, preload: &[String]) {
        let _ = self.barrier.registry.set(Arc::downgrade(registry));
        let _ = self.barrier.preload.set(preload.to_vec());
        let after = self
            .after
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let barrier = Arc::clone(&self.barrier);
        let task = tokio::spawn(async move {
            let _ = barrier.wait().await;
            if let Some(after) = after {
                after.await;
            }
        });
        // A second bind would drop its own task, and so end it at once.
        let _ = self.background.set(AbortOnDrop(task));
    }

    /// Returns once every server answered and their tools joined the
    /// registry; at once if that is so already.
    pub async fn settled(&self) {
        self.barrier.probe.settled().await;
    }

    /// Waits until every enabled server answered or the bound passed, then
    /// has the registry take the tools there are.
    ///
    /// # Errors
    ///
    /// A server the configuration marks required did not start and offer a
    /// tool within its own timeout.
    pub async fn wait(&self) -> anyhow::Result<()> {
        self.barrier.wait().await
    }
}

impl Barrier {
    async fn wait(&self) -> anyhow::Result<()> {
        if self.settled.load(Ordering::Acquire) {
            return Ok(());
        }
        let enabled = self.servers.values().any(|server| server.enabled);
        let answered = !enabled || self.manager.wait_until_settled(self.bound).await;
        if !answered {
            tracing::warn!("MCP tools not all available within the bound; they join later");
        }
        let required = crate::mcp_setup::require_servers(&self.manager, &self.servers).await;
        if let Some(registry) = self.registry.get().and_then(Weak::upgrade) {
            let tools = self.manager.tools().await;
            let told = SharedServerInstructions::default();
            told.set(crate::mcp_setup::instructions(&self.manager).await);
            let served: Vec<Served> = tools.iter().map(Served::from).collect();
            let guided = guided_tools(&told, &served);
            registry.replace_mcp_tools(
                tools
                    .into_iter()
                    .map(|tool| Arc::new(tool) as Arc<dyn Tool>)
                    .collect(),
            );
            if answered {
                registry.add_preload(self.preload.get().map_or(&[], Vec::as_slice));
                registry.add_preload(&guided);
            }
        }
        if answered && required.is_ok() {
            self.settled.store(true, Ordering::Release);
            if self.followed {
                self.probe.settle();
            }
        }
        required
    }
}

#[async_trait::async_trait]
impl sven_tool_registry::PendingTools for ServersSettled {
    async fn settle(&self) -> Result<(), String> {
        self.wait().await.map_err(|error| format!("{error:#}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A barrier on no servers, which settles as soon as it has a registry.
    fn unbound(probe: &SettledProbe) -> Arc<ServersSettled> {
        let (events, _rx) = tokio::sync::mpsc::channel(1);
        let manager = McpManager::new(HashMap::new(), events, false);
        ServersSettled::new(manager, &HashMap::new(), 1_000, probe.clone())
    }

    #[tokio::test]
    async fn the_probe_says_when_the_servers_settled_and_at_once_after() {
        let probe = SettledProbe::default();
        let barrier = unbound(&probe);
        let registry = Arc::new(ToolRegistry::new());
        barrier.bind(&registry, &[]);
        assert!(probe.settled().await, "settled in the background");
        assert!(probe.settled().await, "and at once when asked again");
        barrier.settled().await;
    }

    /// What runs after the settle never ends here, so only dropping the
    /// handle can end the background task; the barrier it holds is gone then.
    #[tokio::test]
    async fn the_background_settle_ends_with_the_handle_that_owns_it() {
        let probe = SettledProbe::default();
        let barrier = unbound(&probe);
        barrier.then(std::future::pending());
        let registry = Arc::new(ToolRegistry::new());
        barrier.bind(&registry, &[]);
        assert!(probe.settled().await);

        drop(barrier);
        probe.ended().await;
        assert!(probe.settled().await, "it had settled before it ended");
    }

    #[tokio::test]
    async fn a_barrier_that_ends_before_it_settled_says_so() {
        let probe = SettledProbe::default();
        drop(unbound(&probe));
        probe.ended().await;
        assert!(!probe.settled().await);
    }

    #[tokio::test]
    async fn a_probe_follows_the_first_barrier_only() {
        let probe = SettledProbe::default();
        let first = unbound(&probe);
        let registry = Arc::new(ToolRegistry::new());
        first.bind(&registry, &[]);
        assert!(probe.settled().await);
        // A later barrier that ends does not end what the probe follows.
        drop(unbound(&probe));
        assert!(!probe.0.borrow().ended);
    }
}
