// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How a sub-agent's ACP `session/update` notifications appear to the parent:
//! as [`SubagentUpdate`]s, plus the assistant text they carry.

use agent_client_protocol::{ContentBlock, SessionUpdate, ToolCallStatus};
use serde_json::Value;
use tracing::debug;

use sven_tool_api::events::SubagentUpdate;
use sven_vocab::STEP_METRICS_EXTRA_KEY;

/// What a child's `sven.result_shown` record holds.
#[derive(serde::Deserialize)]
struct ResultShown {
    #[serde(default)]
    is_error: bool,
    shown: String,
    #[serde(default)]
    raw: Option<String>,
}

/// Convert one ACP [`SessionUpdate`] into zero or more [`SubagentUpdate`]s and
/// an optional text chunk to append to `final_text`.
///
/// The function is pure - callers append the returned text to their accumulator
/// explicitly, keeping side effects visible at the call site.
pub(super) fn session_update_to_subagent_updates(
    update: &SessionUpdate,
) -> (Vec<SubagentUpdate>, Option<String>) {
    let mut updates = Vec::new();
    let mut text_chunk: Option<String> = None;

    match update {
        SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            ContentBlock::Text(t) => {
                text_chunk = Some(t.text.clone());
                updates.push(SubagentUpdate::TextDelta(t.text.clone()));
            }
            other => {
                debug!(
                    "task: dropping non-text AgentMessageChunk content variant: {:?}",
                    std::mem::discriminant(other)
                );
            }
        },
        SessionUpdate::AgentThoughtChunk(chunk) => match &chunk.content {
            ContentBlock::Text(t) => {
                updates.push(SubagentUpdate::ThinkingDelta(t.text.clone()));
            }
            other => {
                debug!(
                    "task: dropping non-text AgentThoughtChunk content variant: {:?}",
                    std::mem::discriminant(other)
                );
            }
        },
        SessionUpdate::ToolCall(tc) => {
            let id = tc.tool_call_id.to_string();
            let name = tc.title.clone();
            match tc.status {
                ToolCallStatus::InProgress => {
                    let args = tc.raw_input.clone().unwrap_or(Value::Null);
                    updates.push(SubagentUpdate::ToolCallStarted { id, name, args });
                }
                ToolCallStatus::Completed => {
                    let output = tc
                        .raw_output
                        .as_ref()
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .unwrap_or_default();
                    updates.push(SubagentUpdate::ToolCallFinished {
                        id,
                        name,
                        output,
                        is_error: false,
                    });
                }
                ToolCallStatus::Failed => {
                    let output = tc
                        .raw_output
                        .as_ref()
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .unwrap_or_default();
                    updates.push(SubagentUpdate::ToolCallFinished {
                        id,
                        name,
                        output,
                        is_error: true,
                    });
                }
                _ => {}
            }
        }
        SessionUpdate::ToolCallUpdate(update) => {
            let shown = update
                .meta
                .as_ref()
                .and_then(|meta| meta.get(super::RESULT_SHOWN_META_KEY))
                .and_then(|value| serde_json::from_value::<ResultShown>(value.clone()).ok());
            if let Some(shown) = shown {
                updates.push(SubagentUpdate::ResultShown {
                    id: update.tool_call_id.to_string(),
                    is_error: shown.is_error,
                    shown: shown.shown,
                    raw: shown.raw,
                });
            }
        }
        SessionUpdate::Plan(plan) => {
            // Serialize the plan to a text delta so the parent TUI can display
            // the child's todo list without needing a separate SubagentUpdate
            // variant.  Empty plans (heartbeat pings) are silently dropped.
            if !plan.entries.is_empty() {
                let mut text = String::from("[Plan]\n");
                for entry in &plan.entries {
                    let status_icon = match entry.status {
                        agent_client_protocol::PlanEntryStatus::Completed => "✓",
                        agent_client_protocol::PlanEntryStatus::InProgress => "→",
                        _ => "○",
                    };
                    text.push_str(&format!("  {status_icon} {}\n", entry.content));
                }
                updates.push(SubagentUpdate::TextDelta(text));
            }
        }
        SessionUpdate::CurrentModeUpdate(mode_update) => {
            let mode_text = format!("[Mode: {}]\n", mode_update.current_mode_id.0);
            updates.push(SubagentUpdate::TextDelta(mode_text));
        }
        SessionUpdate::UsageUpdate(usage) => {
            if let Some(record) = usage
                .meta
                .as_ref()
                .and_then(|m| m.get(STEP_METRICS_EXTRA_KEY))
            {
                match serde_json::from_value(record.clone()) {
                    Ok(request) => updates.push(SubagentUpdate::RequestLedger(Box::new(request))),
                    Err(e) => debug!("task: dropping unreadable token ledger record: {e}"),
                }
            }
            if let Some(ref cost) = usage.cost {
                updates.push(SubagentUpdate::TokenUsage {
                    cost_usd: cost.amount,
                });
            }
        }
        _ => {}
    }

    (updates, text_chunk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::{ToolCallUpdate, ToolCallUpdateFields};

    #[test]
    fn the_text_a_child_s_model_was_shown_is_read_from_its_update() {
        let mut meta = agent_client_protocol::Meta::new();
        meta.insert(
            crate::task_tool::RESULT_SHOWN_META_KEY.to_string(),
            serde_json::json!({"is_error": true, "shown": "error: boom", "raw": "boom"}),
        );
        let update = SessionUpdate::ToolCallUpdate(
            ToolCallUpdate::new("t1", ToolCallUpdateFields::new()).meta(meta),
        );
        let (updates, text) = session_update_to_subagent_updates(&update);
        assert_eq!(text, None);
        assert_eq!(
            updates,
            vec![SubagentUpdate::ResultShown {
                id: "t1".into(),
                is_error: true,
                shown: "error: boom".into(),
                raw: Some("boom".into()),
            }]
        );
    }

    #[test]
    fn an_update_without_the_record_is_ignored_as_before() {
        let update =
            SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("t1", ToolCallUpdateFields::new()));
        assert_eq!(session_update_to_subagent_updates(&update).0, vec![]);
    }

    /// v9.1.1 sent no `sven.result_shown` update: a child of that release
    /// still yields exactly its finished call, whose output stands as the
    /// observation.
    #[test]
    fn a_child_of_v9_1_1_still_finishes_its_calls_with_their_output() {
        let update: SessionUpdate = serde_json::from_str(
            r#"{"sessionUpdate":"tool_call","toolCallId":"t1","title":"read_file",
                "kind":"read","status":"completed","rawOutput":"hello"}"#,
        )
        .expect("a v9.1.1 tool call parses");
        assert_eq!(
            session_update_to_subagent_updates(&update).0,
            vec![SubagentUpdate::ToolCallFinished {
                id: "t1".into(),
                name: "read_file".into(),
                output: "hello".into(),
                is_error: false,
            }]
        );
    }
}
