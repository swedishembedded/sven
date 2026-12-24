// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping a person in control of
// what an agent may do in their editor for its clients. If your team needs
// expertise in Agent Client Protocol integrations then you can procure our
// services by sending an email to info@swedishembedded.com.
//! How an editor's session asks the client before a call runs: the
//! permission requester behind `session/request_permission`, and the
//! responder of the kernel's gates that uses it.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::{
    PermissionOption, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    SelectedPermissionOutcome, ToolCallUpdate, ToolCallUpdateFields,
};
use sven_bootstrap::session_handles::HumanGate;
use sven_bootstrap::task_tool::CAPABILITY_META_KEY;
use sven_hsm::ToolCapability;
use tokio::sync::{mpsc, oneshot};
use tracing::warn;

use crate::conn::ConnMessage;

/// Implements [`sven_tool_api::PermissionRequester`] by forwarding permission
/// requests to the IDE over ACP via the `session/request_permission` method.
///
/// Created per session in [`SvenAcpAgent::new_session`] and passed to
/// [`SessionOptions::permission_requester`] so that tools with
/// `ApprovalPolicy::Ask` gate their execution on an explicit IDE approval.
pub(crate) struct AcpPermissionRequester {
    pub(crate) session_id: String,
    pub(crate) conn_tx: mpsc::UnboundedSender<ConnMessage>,
    /// How long to wait for the answer before denying the call. Always
    /// bounded: a client that never answers must not stall the session.
    pub(crate) timeout: Duration,
}

#[async_trait::async_trait]
impl sven_tool_api::PermissionRequester for AcpPermissionRequester {
    async fn request_permission(
        &self,
        call: &sven_tool_api::ToolCall,
        capability: ToolCapability,
    ) -> bool {
        self.ask(call, capability).await
    }
}

impl AcpPermissionRequester {
    /// Asks the client about `call`, naming `capability` in the request's
    /// `_meta`; `false` unless the client allows it within the timeout.
    async fn ask(&self, call: &sven_tool_api::ToolCall, capability: ToolCapability) -> bool {
        // Clone all borrowed data up-front so the future is 'static and Send.
        let call_id = call.id.clone();
        let call_name = call.name.clone();
        let call_args = call.args.clone();
        let session_id = self.session_id.clone();
        let conn_tx = self.conn_tx.clone();

        // A unit variant always serializes, to its name.
        let meta = serde_json::to_value(capability).ok().map(|cap| {
            let mut meta = serde_json::Map::new();
            meta.insert(CAPABILITY_META_KEY.to_string(), cap);
            meta
        });
        let tool_call_update = ToolCallUpdate::new(
            call_id,
            ToolCallUpdateFields::new()
                .title(call_name.clone())
                .raw_input(call_args),
        )
        .meta(meta);

        let allow_once_id = "allow_once";
        let reject_once_id = "reject_once";

        let options = vec![
            PermissionOption::new(allow_once_id, "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new(reject_once_id, "Reject", PermissionOptionKind::RejectOnce),
        ];

        let allow_ids: HashSet<String> = options
            .iter()
            .filter(|o| {
                matches!(
                    o.kind,
                    PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
                )
            })
            .map(|o| o.option_id.0.to_string())
            .collect();

        let request = RequestPermissionRequest::new(session_id, tool_call_update, options);

        let (response_tx, response_rx) = oneshot::channel();
        if conn_tx
            .send(ConnMessage::RequestPermission {
                request,
                response_tx,
            })
            .is_err()
        {
            warn!(
                tool = %call_name,
                "ACP permission request failed: conn_tx closed - denying"
            );
            return false;
        }

        let answered = tokio::time::timeout(self.timeout, response_rx).await;
        match answered {
            Ok(Ok(response)) => match &response.outcome {
                RequestPermissionOutcome::Selected(SelectedPermissionOutcome {
                    option_id, ..
                }) => allow_ids.contains(&option_id.0.to_string()),
                RequestPermissionOutcome::Cancelled | _ => false,
            },
            Ok(Err(_)) => {
                warn!(tool = %call_name, "ACP permission response channel dropped - denying");
                false
            }
            Err(_) => {
                warn!(
                    tool = %call_name,
                    "ACP permission request timed out after {}s - denying",
                    self.timeout.as_secs()
                );
                false
            }
        }
    }
}

/// Answers a session's kernel gates. ACP carries no question from the agent
/// to the client, so nobody can answer one: it is answered at once, saying
/// so. An approval (manual only) goes to the client with the call's
/// capability, bounded by the permission timeout.
pub(crate) fn gate_responder(
    requester: Arc<AcpPermissionRequester>,
) -> sven_bootstrap::session_handles::HumanGateResponder {
    Arc::new(move |gate| match gate {
        HumanGate::Question { reply_tx, .. } => {
            let _ = reply_tx.send(sven_tool_api::NO_USER_ANSWER.to_string());
        }
        HumanGate::Approval {
            capability,
            call,
            reply_tx,
            ..
        } => {
            let requester = Arc::clone(&requester);
            tokio::spawn(async move {
                let approved = match call {
                    Some(call) => {
                        let call = sven_tool_api::ToolCall {
                            id: uuid::Uuid::new_v4().to_string(),
                            name: call.name,
                            args: call.args,
                        };
                        requester.ask(&call, capability).await
                    }
                    None => false,
                };
                let _ = reply_tx.send(approved);
            });
        }
    })
}
