// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that keep taking keys
// while an editor or an agent is slow, for its clients. If your team needs
// expertise in responsive terminal user interfaces then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The Neovim bridge as an effect carried out off the drawing task
//! (SL-SPEC-012 RSP-1 to RSP-3). A handler describes what Neovim must do as
//! a [`NvimOp`]; one worker task takes the ops in order and calls the
//! bridge, which may wait for the editor or for its lock. What Neovim
//! answers (the buffer's text) comes back as an [`Answer`](crate::app::view_host::Answer)
//! that a synchronous handler applies.

use std::sync::Arc;

use sven_tui_nvim::NvimBridge;
use tokio::sync::mpsc;

use sven_model::{MessageContent, Role};

use crate::app::view_host::Answer;
use crate::app::App;
use crate::chat::{markdown::parse_markdown_to_messages, segment::ChatSegment};

/// How many ops wait for the worker before the application keeps them
/// itself ([`Outbox`](crate::app::outbox::Outbox)).
const QUEUE: usize = 64;

/// Why the buffer's text is read: what the answer is applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BufferRead {
    /// The person's text goes to the agent: the buffer, as edited in
    /// Neovim, is first taken as the conversation.
    Send,
    /// The editor's submit (`:w`): the buffer is the next request.
    Submit,
}

/// One thing Neovim is asked to do.
#[derive(Debug)]
pub(crate) enum NvimOp {
    /// Replaces the conversation buffer; `locked` leaves it read-only (an
    /// answer is streaming).
    SetBuffer { content: String, locked: bool },
    /// Sets whether the buffer can be edited.
    Modifiable(bool),
    /// Keys, in Neovim's notation.
    Input(String),
    /// The size of the editor's screen.
    Resize { width: u16, height: u16 },
    /// Redraws the marks of the todo list.
    RefreshTodo,
    /// Reads the buffer's text; the answer says why.
    ReadBuffer(BufferRead),
}

impl NvimOp {
    /// Whether this op is made useless by a newer op of the same kind: a
    /// buffer replaced again before the first was carried out.
    fn is_superseded_by(&self, newer: &NvimOp) -> bool {
        matches!(
            (self, newer),
            (NvimOp::SetBuffer { .. }, NvimOp::SetBuffer { .. })
        )
    }
}

/// Starts the worker for `bridge`; its answers go to `answers`.
pub(crate) fn spawn_worker(
    bridge: Arc<tokio::sync::Mutex<NvimBridge>>,
    answers: mpsc::UnboundedSender<Answer>,
) -> mpsc::Sender<NvimOp> {
    let (tx, mut rx) = mpsc::channel::<NvimOp>(QUEUE);
    tokio::spawn(async move {
        while let Some(op) = rx.recv().await {
            carry_out(&bridge, op, &answers).await;
        }
    });
    tx
}

async fn carry_out(
    bridge: &tokio::sync::Mutex<NvimBridge>,
    op: NvimOp,
    answers: &mpsc::UnboundedSender<Answer>,
) {
    let mut bridge = bridge.lock().await;
    match op {
        NvimOp::SetBuffer { content, locked } => {
            if let Err(e) = bridge.set_modifiable(true).await {
                tracing::error!("Failed to set buffer modifiable for update: {}", e);
            }
            if let Err(e) = bridge.set_buffer_content(&content).await {
                tracing::error!("Failed to update Neovim buffer: {}", e);
            }
            if locked {
                if let Err(e) = bridge.set_modifiable(false).await {
                    tracing::error!("Failed to set buffer non-modifiable: {}", e);
                }
            }
        }
        NvimOp::Modifiable(on) => {
            if let Err(e) = bridge.set_modifiable(on).await {
                tracing::error!("Failed to set buffer modifiable: {}", e);
            }
        }
        NvimOp::Input(keys) => {
            if let Err(e) = bridge.send_input(&keys).await {
                tracing::error!("Failed to send key to Neovim: {}", e);
            }
        }
        NvimOp::Resize { width, height } => {
            if let Err(e) = bridge.resize(width, height).await {
                tracing::error!("Failed to resize Neovim UI: {}", e);
            }
        }
        NvimOp::RefreshTodo => {
            if let Err(e) = bridge.refresh_todo_display().await {
                tracing::warn!("Failed to refresh todo display: {}", e);
            }
        }
        NvimOp::ReadBuffer(why) => {
            let content = bridge
                .get_buffer_content()
                .await
                .map_err(|e| format!("Failed to get buffer content: {e}"));
            let _ = answers.send(Answer::NvimBuffer { why, content });
        }
    }
}

impl App {
    /// Asks Neovim to do `op`, in order after the ops before it, and
    /// without waiting. Nothing when there is no Neovim.
    pub(crate) fn nvim_do(&mut self, op: NvimOp) {
        let Some(tx) = &self.nvim.ops else {
            return;
        };
        let _ = self
            .nvim
            .outbox
            .send_replacing(tx, op, NvimOp::is_superseded_by);
    }

    /// Asks Neovim for the buffer's text; [`App::nvim_buffer_read`] gets it.
    pub(crate) fn nvim_read_buffer(&mut self, why: BufferRead) {
        self.background.expect_answer();
        self.nvim_do(NvimOp::ReadBuffer(why));
    }

    /// Applies the text of Neovim's buffer, read for `why`. Whether to quit.
    pub(crate) fn nvim_buffer_read(
        &mut self,
        why: BufferRead,
        content: Result<String, String>,
    ) -> bool {
        let content = match content {
            Ok(content) => Some(content),
            Err(why) => {
                tracing::error!("{why}");
                None
            }
        };
        match why {
            BufferRead::Send => {
                let Some(qm) = self.nvim.sending.pop_front() else {
                    return false;
                };
                if let Some(content) = content {
                    self.adopt_nvim_buffer(&content);
                }
                self.enqueue_or_send(qm);
                false
            }
            BufferRead::Submit => content.is_some_and(|markdown| self.submit_buffer(&markdown)),
        }
    }

    /// The buffer as edited in Neovim becomes the conversation.
    fn adopt_nvim_buffer(&mut self, content: &str) {
        match parse_markdown_to_messages(content) {
            Ok(messages) if !messages.is_empty() => {
                self.chat
                    .set_segments(messages.iter().cloned().map(ChatSegment::Message).collect());
                self.chat.tool_args.clear();
                for m in &messages {
                    if let MessageContent::ToolCall {
                        tool_call_id,
                        function,
                    } = &m.content
                    {
                        self.chat
                            .tool_args
                            .insert(tool_call_id.clone(), function.name.clone());
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::debug!("adopt_nvim_buffer: parse error - keeping existing: {e}");
            }
        }
    }

    /// The editor's submit: `markdown`, the buffer, is the conversation and
    /// its last user message the next request. Whether to quit.
    fn submit_buffer(&mut self, markdown: &str) -> bool {
        match parse_markdown_to_messages(markdown) {
            Ok(messages) => {
                if messages.is_empty() {
                    tracing::warn!("Empty buffer, nothing to submit");
                    return false;
                }
                let new_user_content = messages
                    .iter()
                    .rev()
                    .find(|m| m.role == Role::User)
                    .and_then(|m| m.as_text())
                    .unwrap_or("")
                    .to_string();
                if new_user_content.is_empty() {
                    tracing::warn!("No user message found in buffer");
                    return false;
                }
                let trimmed = new_user_content.trim();
                if trimmed.starts_with('/') {
                    return self.submit_nvim_command(trimmed);
                }
                self.chat.set_segments(
                    messages
                        .iter()
                        .map(|m| ChatSegment::Message(m.clone()))
                        .collect(),
                );
                self.chat.tool_args.clear();
                for msg in &messages {
                    if let MessageContent::ToolCall {
                        tool_call_id,
                        function,
                    } = &msg.content
                    {
                        self.chat
                            .tool_args
                            .insert(tool_call_id.clone(), function.name.clone());
                    }
                }
                self.rerender_chat();
                self.scroll_to_bottom();
                // Strip the trailing user message from the history
                // because `replace_history_and_submit` will re-append
                // it via `new_user_content`.  Without this the user
                // message appears twice ([..., User:"Hi", User:"Hi"]),
                // which causes the model to treat it as a new prompt
                // after the tool-use round and generate an extra reply.
                let last_user_pos = messages.iter().rposition(|m| m.role == Role::User);
                let history = if let Some(pos) = last_user_pos {
                    messages[..pos].to_vec()
                } else {
                    messages
                };
                self.send_resubmit_to_agent(
                    history,
                    crate::app::QueuedMessage::plain(new_user_content),
                );
            }
            Err(e) => {
                tracing::error!("Failed to parse buffer markdown: {}", e);
                return false;
            }
        }

        false
    }
}
