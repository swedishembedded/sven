// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven harness run --control-socket PATH`: the run served on a local
//! control socket while it executes, as a headless run serves its
//! conversation (`sven_frontend::control_socket`).
//!
//! The socket names the run by its run id and shows it running from start
//! to end: every session event of the run goes to attached clients, a model
//! turn ending inside the run included, and the run's end ends the session.
//! Each message a client sends steers the run
//! ([`sven_sdk::HarnessSteering`]): the next model turn of an agent step
//! reads it as the person's message, and the run's recording keeps it.
//!
//! Swedish Embedded AB implements solutions for correcting an autonomous
//! agent run without stopping it for its clients. If your team needs
//! expertise in supervised agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::Path;

use sven_sdk::{HarnessRun, SessionEvent};

/// The control socket of one executing run.
pub(super) struct HarnessControl {
    #[cfg(unix)]
    server: sven_frontend::control_socket::ControlServer,
    steering: sven_sdk::HarnessSteering,
}

impl HarnessControl {
    /// Serves `run` at `path`.
    ///
    /// # Errors
    ///
    /// The socket cannot be bound, or this platform has no Unix sockets.
    pub(super) fn serve(path: &Path, run: &HarnessRun) -> anyhow::Result<Self> {
        #[cfg(unix)]
        {
            let id = uuid::Uuid::parse_str(run.run_id()).unwrap_or_else(|_| {
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, run.run_id().as_bytes())
            });
            let server = sven_frontend::control_socket::ControlServer::bind(
                path,
                sven_frontend::control_socket::ServedSession {
                    id,
                    mode: sven_vocab::AgentMode::Agent,
                    working_dir: None,
                },
            )?;
            server.turn_started(&format!("harness run {}", run.run_id()));
            Ok(Self {
                server,
                steering: run.steering(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (path, run);
            anyhow::bail!("--control-socket needs Unix sockets, which this platform lacks")
        }
    }

    /// Tells every client about `event`. A model turn's end is not the
    /// run's: the session stays running until [`Self::ended`].
    pub(super) fn publish(&self, event: &SessionEvent) {
        #[cfg(unix)]
        if !matches!(
            event,
            SessionEvent::TurnComplete | SessionEvent::Aborted { .. }
        ) {
            self.server.publish(event);
        }
        #[cfg(not(unix))]
        let _ = event;
    }

    /// Hands a client's message to the run.
    pub(super) fn steer(&self, text: &str) {
        if !self.steering.steer(text) {
            eprintln!(
                "[sven:harness] a steering message was not delivered: the run is busy or over"
            );
        }
    }

    /// The run is over: clients see its end, and the socket takes no more
    /// messages.
    pub(super) fn ended(&mut self) {
        #[cfg(unix)]
        {
            self.server.publish(&SessionEvent::TurnComplete);
            while let Some(late) = self.server.try_recv() {
                eprintln!(
                    "[sven:harness] a message arrived as the run ended and was not delivered ({} bytes)",
                    late.text.len()
                );
            }
            let _ = self.server.close_if_idle();
        }
    }
}

/// The next message a client of `control` sent; never, without one.
/// Cancel-safe.
pub(super) async fn message(control: Option<&mut HarnessControl>) -> String {
    #[cfg(unix)]
    if let Some(control) = control {
        if let Some(sent) = control.server.recv().await {
            return sent.text;
        }
    }
    #[cfg(not(unix))]
    let _ = control;
    std::future::pending().await
}
