// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for delegating work between agents
// without losing what the delegate reported for its clients. If your team
// needs expertise in agent-to-agent protocols then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The ACP connection to a sub-agent's process.
//!
//! The protocol crate reads the child's messages in one task, resolves a
//! response there at once, and hands every notification to a dispatcher task
//! that starts a handler for it. A prompt's response could so be seen before
//! the notifications the child sent ahead of it were handled, and the end of
//! a child's turn (its last text, its last call's outcome) was lost to the
//! parent. Here every handler runs as far as it can the moment the
//! dispatcher starts it, in the order the child sent the messages; only a
//! handler that has to wait (a permission request put to a person) goes on
//! as a task of its own. A notification handler never waits, so all of them
//! are handled before a response that followed them can wake its caller.

use agent_client_protocol::{Client, ClientSideConnection};
use futures::future::LocalBoxFuture;
use futures::FutureExt as _;
use tokio_util::compat::{TokioAsyncReadCompatExt as _, TokioAsyncWriteCompatExt as _};

/// The connection to a child that reads `to_child` and writes `from_child`,
/// with `client` answering it, and the I/O future the caller runs.
pub(super) fn open<C: Client + 'static>(
    client: C,
    to_child: impl tokio::io::AsyncWrite + Unpin + 'static,
    from_child: impl tokio::io::AsyncRead + Unpin + 'static,
) -> (
    ClientSideConnection,
    impl std::future::Future<Output = agent_client_protocol::Result<()>>,
) {
    ClientSideConnection::new(
        client,
        to_child.compat_write(),
        from_child.compat(),
        start_in_order,
    )
}

/// Runs `handler` now as far as it goes; what is left of it, if anything,
/// runs as a task of its own on the current local set.
fn start_in_order(mut handler: LocalBoxFuture<'static, ()>) {
    if (&mut handler).now_or_never().is_none() {
        tokio::task::spawn_local(handler);
    }
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::{
        Agent as _, ContentBlock, ContentChunk, PromptRequest, PromptResponse,
        RequestPermissionRequest, RequestPermissionResponse, Result as AcpResult,
        SessionNotification, SessionUpdate, StopReason,
    };
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

    use super::*;

    struct Recorder(futures::channel::mpsc::UnboundedSender<SessionNotification>);

    #[async_trait::async_trait(?Send)]
    impl Client for Recorder {
        async fn request_permission(
            &self,
            _: RequestPermissionRequest,
        ) -> AcpResult<RequestPermissionResponse> {
            Err(agent_client_protocol::Error::method_not_found())
        }

        async fn session_notification(&self, args: SessionNotification) -> AcpResult<()> {
            let _ = self.0.unbounded_send(args);
            Ok(())
        }
    }

    fn line(value: serde_json::Value) -> String {
        format!("{value}\n")
    }

    /// A child that streams its answer and ends the turn in one write: every
    /// chunk is with the parent by the time the prompt's response is.
    #[tokio::test]
    async fn every_notification_sent_before_a_response_is_handled_before_it_resolves() {
        const CHUNKS: usize = 200;
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let (parent, child) = tokio::io::duplex(1 << 20);
                let (from_child, to_child) = tokio::io::split(parent);
                let (seen, mut handled) = futures::channel::mpsc::unbounded();
                let (connection, io) = open(Recorder(seen), to_child, from_child);
                tokio::task::spawn_local(io);
                tokio::task::spawn_local(async move {
                    let (reader, mut writer) = tokio::io::split(child);
                    let mut request = String::new();
                    tokio::io::BufReader::new(reader)
                        .read_line(&mut request)
                        .await
                        .expect("the prompt arrives");
                    let id = serde_json::from_str::<serde_json::Value>(&request)
                        .expect("a JSON-RPC request")["id"]
                        .clone();
                    let mut script = String::new();
                    for n in 0..CHUNKS {
                        let chunk = SessionNotification::new(
                            "s1",
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::from(format!("w{n} ")),
                            )),
                        );
                        script.push_str(&line(serde_json::json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": chunk,
                        })));
                    }
                    script.push_str(&line(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": PromptResponse::new(StopReason::EndTurn),
                    })));
                    writer.write_all(script.as_bytes()).await.expect("written");
                    std::future::pending::<()>().await;
                });
                let response = connection
                    .prompt(PromptRequest::new("s1", Vec::new()))
                    .await
                    .expect("the prompt is answered");
                assert_eq!(response.stop_reason, StopReason::EndTurn);
                let mut count = 0;
                while handled.try_recv().is_ok() {
                    count += 1;
                }
                assert_eq!(count, CHUNKS, "every chunk was handled first");
            })
            .await;
    }
}
