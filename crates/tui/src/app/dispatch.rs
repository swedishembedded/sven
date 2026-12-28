// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Action dispatcher: routes every `Action` variant to `App` state
//! mutations. The raw input-buffer editing keys live in `dispatch_input.rs`
//! and the chat-pane interaction keys (segment ops, scrolling, search,
//! mouse) live in `dispatch_chat.rs`; this file is the top-level router plus
//! everything else - focus/navigation, the message queue, slash-command
//! completion, submit, and the team picker.

use sven_model::Message;

use crate::ui::FocusPane;
use crate::{
    app::App,
    chat::segment::{messages_for_resubmit, ChatSegment},
    commands::{completion::CompletionItem, parse, CommandContext, ParsedCommand},
    keys::Action,
    overlay::completion::CompletionOverlay,
};

impl App {
    // ── Action dispatcher ─────────────────────────────────────────────────────

    pub(crate) async fn dispatch(&mut self, action: Action) -> bool {
        // The chat takes a move of focus or a resize first (FOC-3, WIN-9):
        // up and down move between its transcript, queue and input box, and
        // in the input box a taller or shorter pane is a taller or shorter
        // input box. At its edge the window system moves between panes.
        if self.chat_has_focus() {
            match action {
                Action::NavUp | Action::NavDown => {
                    let before = self.ui.focus;
                    self.focus_neighbour_pane(action == Action::NavDown);
                    if self.ui.focus != before {
                        return false;
                    }
                }
                Action::PaneTaller | Action::PaneShorter if self.ui.focus == FocusPane::Input => {
                    let resize = if action == Action::PaneTaller {
                        Action::ResizeInputGrow
                    } else {
                        Action::ResizeInputShrink
                    };
                    return self.dispatch_input(resize).await;
                }
                _ => {}
            }
        }
        if self.window_command(&action).await {
            return false;
        }
        // Route input-manipulation actions to the edit buffer whenever we are in
        // any edit mode - both chat-segment edits and queue-item edits.
        if self.edit.active() {
            if let Some((buf, cur)) = self.apply_input_to_edit(&action) {
                self.edit.buffer = buf;
                self.edit.cursor = cur;
                // Live-preview only makes sense for chat segments (not queue items).
                if self.edit.message_index.is_some() {
                    self.update_editing_segment_live();
                    self.rerender_chat().await;
                }
                return false;
            }
        }

        // Raw input-buffer editing and chat-pane interaction each have their
        // own cohesive dispatcher (see module docs above); every other
        // action is handled directly below.
        match &action {
            Action::InputChar(_)
            | Action::InputNewline
            | Action::InputBackspace
            | Action::InputDelete
            | Action::InputMoveCursorLeft
            | Action::InputMoveCursorRight
            | Action::InputMoveWordLeft
            | Action::InputMoveWordRight
            | Action::InputMoveLineStart
            | Action::InputMoveLineEnd
            | Action::InputMoveLineUp
            | Action::InputMoveLineDown
            | Action::InputPageUp
            | Action::InputPageDown
            | Action::InputDeleteToEnd
            | Action::InputDeleteToStart
            | Action::InputHistoryUp
            | Action::InputHistoryDown
            | Action::ResizeInputGrow
            | Action::ResizeInputShrink
            | Action::InputScrollUp
            | Action::InputScrollDown => return self.dispatch_input(action).await,

            Action::EditMessageAtCursor
            | Action::DeleteChatSegment
            | Action::RemoveChatSegment
            | Action::CopySegment
            | Action::CopyAll
            | Action::RerunFromSegment
            | Action::EditMessageConfirm
            | Action::InputEscape
            | Action::EditMessageCancel
            | Action::SubmitBufferToAgent
            | Action::ChatHighlightDown
            | Action::ChatHighlightUp
            | Action::ShowChatHelp
            | Action::ScrollUp
            | Action::ScrollDown
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollFullPageUp
            | Action::ScrollFullPageDown
            | Action::ScrollTop
            | Action::ScrollBottom
            | Action::SearchOpen
            | Action::SearchClose
            | Action::SearchInput(_)
            | Action::SearchBackspace
            | Action::SearchNextMatch
            | Action::SearchPrevMatch
            | Action::ToggleChatItem
            | Action::ExpandChatItem
            | Action::CollapseChatItem
            | Action::OpenChatItem
            | Action::ActivateChatItem
            | Action::ChatContentClick { .. }
            | Action::SelectionExtend { .. }
            | Action::SelectionFinish
            | Action::SelectionClear
            | Action::NvimScrollUp
            | Action::NvimScrollDown => return self.dispatch_chat(action).await,

            _ => {}
        }

        match action {
            Action::FocusInput => {
                self.ui.focus = FocusPane::Input;
            }
            // Normal mode: the conversation has the keys; the text stays.
            Action::LeaveInsert => {
                self.ui.focus = FocusPane::Chat;
            }
            Action::OpenLibrary => self.open_view("library").await,
            Action::OpenPalette => self.open_palette(),
            Action::OpenChanges => self.open_view("changes").await,
            Action::OpenWork => self.open_view("work").await,
            Action::OpenAttention => self.open_view("attention").await,
            Action::OpenRecord => self.open_record(),
            Action::FocusActivity => self.focus_activity(),
            Action::ActivityNavUp => self.step_activity(false),
            Action::ActivityNavDown => self.step_activity(true),
            Action::ToggleActivity => self.toggle_activity(),
            Action::ActivateActivity => self.activate_activity().await,
            Action::LeaveActivity => self.leave_activity(),
            Action::ActivityClick { row } => self.click_activity(row).await,
            Action::FocusQueue => {
                if !self.queue.messages.is_empty() {
                    if self.queue.selected.is_none() {
                        self.queue.selected = Some(0);
                    }
                    self.ui.focus = FocusPane::Queue;
                }
            }
            Action::QueueNavUp => {
                if let Some(sel) = self.queue.selected {
                    self.queue.selected = Some(sel.saturating_sub(1));
                } else if !self.queue.messages.is_empty() {
                    self.queue.selected = Some(0);
                }
            }
            Action::QueueNavDown => {
                let len = self.queue.messages.len();
                if len > 0 {
                    let sel = self.queue.selected.unwrap_or(0);
                    self.queue.selected = Some((sel + 1).min(len - 1));
                }
            }
            Action::QueueEditSelected => {
                if let Some(idx) = self.queue.selected {
                    if let Some(qm) = self.queue.messages.get(idx) {
                        let text = qm.content.clone();
                        self.edit.queue_index = Some(idx);
                        self.edit.cursor = text.len();
                        self.edit.original_text = Some(text.clone());
                        self.edit.buffer = text;
                        self.ui.focus = FocusPane::Input;
                    }
                }
            }

            Action::DeleteQueuedMessage => {
                if let Some(idx) = self.queue.selected {
                    if idx < self.queue.messages.len() {
                        if self.edit.queue_index == Some(idx) {
                            self.edit.clear();
                        }
                        self.queue.messages.remove(idx);
                        if self.queue.messages.is_empty() {
                            self.queue.selected = None;
                            if self.ui.focus == FocusPane::Queue {
                                self.ui.focus = FocusPane::Input;
                            }
                        } else {
                            self.queue.selected = Some(idx.min(self.queue.messages.len() - 1));
                        }
                    }
                }
            }

            Action::Submit => {
                self.ui.completion = None;
                return self.submit_the_box().await;
            }

            Action::CompletionNext => {
                if let Some(overlay) = &mut self.ui.completion {
                    overlay.select_next();
                } else if self.should_show_completion() {
                    self.update_completion_overlay();
                }
            }
            Action::CompletionPrev => {
                if let Some(overlay) = &mut self.ui.completion {
                    overlay.select_prev();
                }
            }
            Action::CompletionSelect => {
                if let Some(overlay) = self.ui.completion.take() {
                    if let Some(item) = overlay.selected_item() {
                        let item = item.clone();
                        self.apply_completion(&item);
                        // If the applied completion produced a slash command, submit it
                        // immediately so the user only has to press Enter once.
                        if self.input.buffer.trim().starts_with('/') {
                            self.ui.completion = None;
                            return self.submit_the_box().await;
                        }
                    }
                }
            }
            Action::CompletionCancel => {
                self.ui.completion = None;
            }

            Action::InterruptAgent => {
                self.interrupt_agent().await;
            }

            Action::CancelRunningTool => {
                self.cancel_running_tool().await;
            }

            Action::ForceSubmitQueuedMessage => {
                if let Some(idx) = self.queue.selected {
                    self.force_submit_queued_message(idx).await;
                }
            }

            Action::QueueSubmitSelected => {
                if let Some(idx) = self.queue.selected {
                    if !self.agent.busy && idx < self.queue.messages.len() {
                        self.queue.abort_pending = false;
                        if let Some(qm) = self.queue.messages.remove(idx) {
                            self.queue.selected = if self.queue.messages.is_empty() {
                                None
                            } else {
                                Some(idx.min(self.queue.messages.len() - 1))
                            };
                            if self.queue.messages.is_empty() && self.ui.focus == FocusPane::Queue {
                                self.ui.focus = FocusPane::Input;
                            }
                            let history = messages_for_resubmit(self.chat.segments());
                            self.chat
                                .push_segment(ChatSegment::Message(Message::user(&qm.content)));
                            self.save_history_async();
                            self.rerender_chat().await;
                            self.chat.auto_scroll = true;
                            self.scroll_to_bottom();
                            self.send_resubmit_to_agent(history, qm).await;
                        }
                    }
                }
            }

            Action::CycleMode => {
                self.session.cycle_mode();
            }

            Action::Help => {
                self.ui.show_help = !self.ui.show_help;
            }

            Action::ToggleVoice => self.toggle_voice(),

            Action::OpenPager => {
                self.open_with(crate::views::viewer::ViewerView::transcript(
                    self.ui.search.current_line(),
                ));
            }

            // ── Session picker actions (`/resume`) ────────────────────────────
            Action::SessionPickerNext
            | Action::SessionPickerPrev
            | Action::SessionPickerSelect
            | Action::SessionPickerClose
            | Action::LibrarySearch
            | Action::LibraryFilter
            | Action::LibraryHere
            | Action::LibraryMark
            | Action::LibraryRename
            | Action::LibraryLabel
            | Action::LibraryFork
            | Action::LibraryDelete => return self.view_action(action).await,

            // ── Mouse-originated actions ──────────────────────────────────────
            Action::QueueClick { index } => {
                // Clear selection (click is outside chat content).
                self.chat.selection_anchor = None;
                self.chat.selection_end = None;
                self.chat.is_selecting = false;

                if index < self.queue.messages.len() {
                    self.queue.selected = Some(index);
                    self.ui.focus = FocusPane::Queue;
                    if let Some(qm) = self.queue.messages.get(index) {
                        let text = qm.content.clone();
                        self.edit.queue_index = Some(index);
                        self.edit.cursor = text.len();
                        self.edit.original_text = Some(text.clone());
                        self.edit.buffer = text;
                        self.ui.focus = FocusPane::Input;
                    }
                }
            }

            _ => {}
        }
        false
    }

    // ── Slash command completion ──────────────────────────────────────────────

    fn command_line_at_cursor(&self) -> (usize, String) {
        let before_cursor = &self.input.buffer[..self.input.cursor];
        let start = before_cursor.rfind('\n').map(|i| i + 1).unwrap_or(0);
        (
            start,
            self.input.buffer[start..self.input.cursor].to_string(),
        )
    }

    pub(crate) fn should_show_completion(&self) -> bool {
        let (_, line) = self.command_line_at_cursor();
        line.starts_with('/') || self.input.buffer.starts_with('/')
    }

    /// `/model` alone: the input box gets `/model ` and its menu of every
    /// model the person can use opens (TUI-24). With nothing listed yet a
    /// toast says so; listings land in the background and the menu fills.
    pub(crate) fn open_model_picker(&mut self) {
        self.ui.focus = FocusPane::Input;
        self.input.buffer = "/model ".to_string();
        self.input.cursor = self.input.buffer.len();
        self.update_completion_overlay();
        if self.ui.completion.is_none() {
            self.ui.push_toast(crate::ui::toast::Toast::info(
                "No model listed yet: the providers are being asked",
            ));
        }
    }

    pub(crate) fn update_completion_overlay(&mut self) {
        let (_, cmd_line) = self.command_line_at_cursor();
        let parse_source = if cmd_line.starts_with('/') {
            cmd_line
        } else {
            self.input.buffer.clone()
        };
        let parsed = parse(&parse_source);
        let ctx = CommandContext {
            providers: &self.config.providers,
            mcp_servers: &self.config.mcp_servers,
            current_model_provider: self.session.model_cfg.provider.clone(),
            current_model_name: self.session.model_cfg.name.clone(),
        };
        let items = self.completion_manager.get_completions(&parsed, &ctx);
        if items.is_empty() {
            self.ui.completion = None;
        } else {
            let prev_selected = self
                .ui
                .completion
                .as_ref()
                .map(|o| o.selected())
                .unwrap_or(0);
            let mut overlay = CompletionOverlay::new(items);
            overlay.list_state.select(Some(
                prev_selected.min(overlay.items.len().saturating_sub(1)),
            ));
            self.ui.completion = Some(overlay);
        }
    }

    pub(crate) fn apply_completion(&mut self, item: &CompletionItem) {
        let (cmd_start, cmd_line) = self.command_line_at_cursor();
        let is_multiline_cmd = cmd_line.starts_with('/') && cmd_start > 0;
        let parse_source = if is_multiline_cmd {
            cmd_line
        } else {
            self.input.buffer.clone()
        };

        let parsed = parse(&parse_source);
        let new_cmd = match parsed {
            ParsedCommand::PartialCommand { .. } => {
                format!("/{} ", item.value.trim_start_matches('/'))
            }
            ParsedCommand::CompletingArgs {
                command,
                arg_index,
                partial: _,
            } => {
                let prefix = if arg_index == 0 {
                    format!("/{} ", command)
                } else {
                    let body = parse_source.trim_end();
                    let base = body.rfind(' ').map(|i| &body[..=i]).unwrap_or(body);
                    base.to_string()
                };
                format!("{}{} ", prefix, item.value)
            }
            _ => return,
        };

        if is_multiline_cmd {
            let after_cursor = self.input.buffer[self.input.cursor..].to_string();
            let before_cmd = self.input.buffer[..cmd_start].to_string();
            self.input.buffer = format!("{}{}{}", before_cmd, new_cmd, after_cursor);
            self.input.cursor = cmd_start + new_cmd.len();
        } else {
            self.input.buffer = new_cmd;
            self.input.cursor = self.input.buffer.len();
        }
        self.update_completion_overlay();
    }

    // ── Edit-buffer live preview ──────────────────────────────────────────────

    pub(crate) fn update_editing_segment_live(&mut self) {
        if let Some(idx) = self.edit.message_index {
            let new_text = self.edit.buffer.clone();
            if let Some(ChatSegment::Message(m)) = self.chat.segments_mut().get_mut(idx) {
                match (&m.role, &mut m.content) {
                    (sven_model::Role::User, sven_model::MessageContent::Text(t)) => *t = new_text,
                    (sven_model::Role::Assistant, sven_model::MessageContent::Text(t)) => {
                        *t = new_text
                    }
                    _ => {}
                }
            }
            self.build_display_from_segments();
            self.ui.search.update_matches(&self.chat.lines);
        }
    }
}
