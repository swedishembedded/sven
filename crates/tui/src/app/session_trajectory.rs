// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A session entry as a saved trajectory, and back: what the TUI writes for
//! a session and what it reads when the session is opened again.

use std::path::PathBuf;
use std::sync::Arc;

use atif::Trajectory;
use chrono::Utc;
use sven_session_store::{ChatUsage, SessionId, SvenSessionMeta};
use tokio::sync::Mutex;

use crate::app::{chat_state::ChatState, session_manager::SessionEntry};

impl SessionEntry {
    /// Restore metadata from a `Trajectory` into a pre-existing entry, keeping
    /// the supplied `id` (so the session manager's `active_id` reference
    /// stays valid) and file-backing info. Used when continuing a loaded
    /// session in the TUI, both native (`is_legacy: false`) and freshly
    /// imported from a legacy YAML chat (`is_legacy: true`).
    pub fn from_trajectory_into(
        trajectory: &Trajectory,
        id: SessionId,
        session_path: Option<PathBuf>,
        is_legacy: bool,
    ) -> Self {
        let meta = SvenSessionMeta::from_trajectory(trajectory);
        let usage = trajectory
            .final_metrics
            .as_ref()
            .map(sven_session_store::final_metrics_to_chat_usage);
        let (total_input_tokens, total_output_tokens, total_cost_usd) = usage
            .map(|u| {
                (
                    u.total_input_tokens,
                    u.total_output_tokens,
                    u.total_cost_usd,
                )
            })
            .unwrap_or((0, 0, 0.0));
        let now = Utc::now();
        Self {
            id,
            parent_id: meta
                .as_ref()
                .and_then(|m| m.parent_session_id.clone())
                .map(SessionId::from_string),
            title: meta
                .as_ref()
                .map(|m| m.title.clone())
                .unwrap_or_else(|| "Untitled".to_string()),
            status: meta.as_ref().map(|m| m.status).unwrap_or_default(),
            labels: meta.as_ref().map(|m| m.labels.clone()).unwrap_or_default(),
            origin: meta.as_ref().and_then(|m| m.origin.clone()),
            session_path: if is_legacy {
                None
            } else {
                session_path.clone()
            },
            is_legacy,
            legacy_path: if is_legacy { session_path } else { None },
            created_at: meta.as_ref().map(|m| m.created_at).unwrap_or(now),
            updated_at: meta.as_ref().map(|m| m.updated_at).unwrap_or(now),
            stored_chat: None,
            copied_context_steps: sven_session_store::copied_context_steps(trajectory),
            stored_input_buffer: None,
            stored_input_cursor: None,
            stored_input_attachments: None,
            stored_queue: None,
            session_state: None,
            buffer_handle: None,
            initial_prompt: None,
            user_origins: user_step_origins(&trajectory.steps),
            // A subagent's turns are its parent agent's; a person's own
            // session goes on with what they type.
            later_origin: meta
                .as_ref()
                .and_then(|m| m.parent_session_id.as_ref())
                .is_none()
                .then_some(sven_vocab::turn::HUMAN_ORIGIN),
            agent_tx: None,
            agent_cancel: Arc::new(Mutex::new(None)),
            busy: false,
            current_tool: None,
            context_pct: 0,
            total_context_tokens: total_input_tokens as u32,
            total_context_pct: 0,
            total_output_tokens: total_output_tokens as u32,
            total_cost_usd,
            cache_hit_pct: 0,
            activity: None,
            goal: sven_session_store::read_goal(trajectory),
            workspace_revision: sven_session_store::working_directory::workspace_revision(
                trajectory,
            )
            .map(|(head, dirty)| sven_workspace::WorkspaceRevision { head, dirty }),
        }
    }

    /// Build an ATIF [`Trajectory`] from this entry, the supplied chat state,
    /// and runtime display metadata.  The entry's `created_at` is preserved
    /// so repeated saves don't reset the trajectory's creation timestamp.
    pub fn to_trajectory(
        &self,
        chat: &ChatState,
        model: Option<String>,
        mode: Option<String>,
    ) -> Trajectory {
        use sven_model::Role;
        use sven_session_store::ConversationRecord;

        let records: Vec<ConversationRecord> = chat
            .segments()
            .iter()
            .filter_map(|seg| match seg {
                crate::chat::segment::ChatSegment::Message(m) => {
                    if m.role == Role::System {
                        None
                    } else {
                        Some(ConversationRecord::Message(m.clone()))
                    }
                }
                crate::chat::segment::ChatSegment::Thinking { content } => {
                    Some(ConversationRecord::Thinking {
                        content: content.clone(),
                    })
                }
                crate::chat::segment::ChatSegment::ContextCompacted {
                    tokens_before,
                    tokens_after,
                    strategy,
                    turn,
                    ..
                } => Some(ConversationRecord::ContextCompacted {
                    tokens_before: *tokens_before,
                    tokens_after: *tokens_after,
                    strategy: Some(strategy.to_string()),
                    turn: Some(*turn),
                }),
                _ => None,
            })
            .collect();

        // Carry the copied-context steps the chat view omitted, or an
        // open→save round trip would permanently delete them.
        let steps = sven_session_store::conversation_records_to_steps_with_copied_context(
            &self.copied_context_steps,
            &records,
        );

        let mut steps = steps;
        self.label_user_steps(&mut steps[self.copied_context_steps.len()..]);
        apply_call_results(&mut steps, &chat.call_results);

        let mut agent = sven_session_store::default_agent_profile();
        if let Some(m) = &model {
            agent = agent.with_model(m.clone());
        }
        let mut trajectory = Trajectory::new(sven_session_store::ATIF_SCHEMA_VERSION, agent);
        trajectory.session_id = Some(self.id.as_str().to_string());
        trajectory.steps = steps;

        let usage = ChatUsage {
            total_input_tokens: self.total_context_tokens as u64,
            total_output_tokens: self.total_output_tokens as u64,
            total_cache_read_tokens: 0,
            total_cache_write_tokens: 0,
            total_cost_usd: self.total_cost_usd,
        };
        if !usage.is_empty() {
            trajectory.final_metrics =
                Some(sven_session_store::chat_usage_to_final_metrics(&usage));
        }

        let meta = SvenSessionMeta {
            title: self.title.clone(),
            status: self.status,
            mode,
            parent_session_id: self.parent_id.as_ref().map(|p| p.as_str().to_string()),
            created_at: self.created_at,
            updated_at: Utc::now(),
            working_directory: sven_session_store::working_directory::current(),
            origin: self.origin.clone().or_else(|| Some("terminal".to_string())),
            labels: self.labels.clone(),
        };
        meta.apply_to_trajectory(&mut trajectory);
        sven_session_store::write_goal(&mut trajectory, self.goal.as_ref());
        if let Some(revision) = &self.workspace_revision {
            sven_session_store::working_directory::record_workspace_revision(
                &mut trajectory,
                &revision.head,
                revision.dirty,
            );
        }
        trajectory
    }

    /// Records on each user step (`steps` holds the chat's own, in order)
    /// where its turn came from: as [`Self::user_origins`] knows it, and
    /// [`Self::later_origin`] past those.
    fn label_user_steps(&self, steps: &mut [atif::TraceStep]) {
        let users = steps
            .iter_mut()
            .filter(|s| s.source == atif::StepOrigin::User);
        for (index, step) in users.enumerate() {
            let origin = match self.user_origins.get(index) {
                Some(known) => known.as_deref(),
                None => self.later_origin,
            };
            if let Some(origin) = origin {
                let extra = step.extra.get_or_insert_with(|| serde_json::json!({}));
                if let Some(object) = extra.as_object_mut() {
                    object
                        .entry("sven")
                        .or_insert_with(|| serde_json::json!({}))["origin"] =
                        serde_json::json!(origin);
                }
            }
        }
    }
}

/// The origins the user steps of a saved trajectory record, in order.
fn user_step_origins(steps: &[atif::TraceStep]) -> Vec<Option<String>> {
    steps
        .iter()
        .filter(|s| s.source == atif::StepOrigin::User && s.is_copied_context != Some(true))
        .map(|s| {
            s.extra
                .as_ref()
                .and_then(|e| e.pointer("/sven/origin"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// Makes each call's observation result what the model was shown, marked as
/// failed where it failed and with the tool's own output where it differs.
fn apply_call_results(
    steps: &mut [atif::TraceStep],
    results: &std::collections::HashMap<String, atif::CallResult>,
) {
    let entries = steps
        .iter_mut()
        .filter_map(|step| step.observation.as_mut())
        .flat_map(|observation| &mut observation.results);
    for entry in entries {
        if let Some(result) = entry.source_call_id.as_ref().and_then(|id| results.get(id)) {
            entry.apply_call_result(result);
        }
    }
}

/// What a saved trajectory records of each call's result: its observation
/// is already what the model was shown, with its failure mark and the tool's
/// own output, so saving it again keeps both.
pub(crate) fn saved_call_results(
    trajectory: &Trajectory,
) -> std::collections::HashMap<String, atif::CallResult> {
    trajectory
        .steps
        .iter()
        .filter_map(|step| step.observation.as_ref())
        .flat_map(|observation| &observation.results)
        .filter_map(|entry| {
            let call_id = entry.source_call_id.clone()?;
            let result = atif::CallResult {
                call_id: call_id.clone(),
                is_error: entry.is_error(),
                shown: None,
                raw: entry.raw_output().map(str::to_string),
            };
            Some((call_id, result))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use sven_model::Message;

    use super::*;
    use crate::chat::segment::ChatSegment;

    fn chat(messages: &[Message]) -> ChatState {
        let mut chat = ChatState::new();
        chat.set_segments(messages.iter().cloned().map(ChatSegment::Message).collect());
        chat
    }

    fn origins(trajectory: &Trajectory) -> Vec<Option<String>> {
        user_step_origins(&trajectory.steps)
    }

    #[test]
    fn turns_a_person_typed_are_saved_as_human_and_the_given_prompt_is_not() {
        let mut entry = SessionEntry::new_blank("t");
        entry.user_origins = vec![None];
        let mut messages = vec![
            Message::user("the task"),
            Message::assistant("done"),
            Message::user("you missed the last line"),
            Message::assistant("fixed"),
        ];
        let saved = entry.to_trajectory(&chat(&messages), None, None);
        let human = Some(sven_vocab::turn::HUMAN_ORIGIN.to_string());
        assert_eq!(origins(&saved), [None, human.clone()]);

        // Opened again and continued: the saved origins stay as they were,
        // and the new typed turn is the person's.
        let reopened = SessionEntry::from_trajectory_into(&saved, entry.id.clone(), None, false);
        messages.extend([Message::user("now commit"), Message::assistant("ok")]);
        let continued = reopened.to_trajectory(&chat(&messages), None, None);
        assert_eq!(origins(&continued), [None, human.clone(), human]);
    }

    #[test]
    fn a_saved_observation_is_what_the_model_was_shown_and_keeps_the_tools_own_output() {
        let entry = SessionEntry::new_blank("t");
        let mut chat = chat(&[
            Message::user("read it"),
            Message::tool_call("c1", "read_file", "{}"),
        ]);
        chat.insert_tool_result("c1", "line 1\nline 2\nline 3", false);
        chat.record_shown_result(
            "c1",
            false,
            "line 1\n[truncated]".into(),
            Some("line 1\nline 2\nline 3".into()),
        );
        let saved = entry.to_trajectory(&chat, None, None);
        let result = |trajectory: &Trajectory| {
            trajectory
                .steps
                .iter()
                .filter_map(|s| s.observation.as_ref())
                .flat_map(|o| o.results.clone())
                .next()
                .expect("the call's result")
        };
        let observed = result(&saved);
        assert_eq!(
            observed.content,
            Some(atif::MessageBody::text("line 1\n[truncated]")),
            "the text the model read"
        );
        assert_eq!(observed.raw_output(), Some("line 1\nline 2\nline 3"));
        assert!(!observed.is_error());

        // Opened again (the chat now holds what the model was shown) and
        // saved again: both stay.
        let mut reopened = ChatState::new();
        reopened.set_segments(
            sven_session_store::steps_to_messages(&saved.steps)
                .into_iter()
                .map(ChatSegment::Message)
                .collect(),
        );
        reopened.call_results = saved_call_results(&saved);
        let resaved = entry.to_trajectory(&reopened, None, None);
        assert_eq!(result(&resaved).content, observed.content);
        assert_eq!(result(&resaved).raw_output(), observed.raw_output());
    }

    #[test]
    fn a_saved_session_keeps_the_revision_its_directory_held_when_it_started() {
        let mut entry = SessionEntry::new_blank("t");
        entry.workspace_revision = Some(sven_workspace::WorkspaceRevision {
            head: "a".repeat(40),
            dirty: true,
        });
        let saved = entry.to_trajectory(&chat(&[Message::user("go")]), None, None);
        assert_eq!(
            sven_session_store::working_directory::workspace_revision(&saved),
            Some(("a".repeat(40), true))
        );
        let reopened = SessionEntry::from_trajectory_into(&saved, entry.id.clone(), None, false);
        assert_eq!(reopened.workspace_revision, entry.workspace_revision);

        entry.workspace_revision = None;
        let outside = entry.to_trajectory(&chat(&[Message::user("go")]), None, None);
        assert_eq!(
            sven_session_store::working_directory::workspace_revision(&outside),
            None,
            "outside a repository nothing is recorded"
        );
    }
}
