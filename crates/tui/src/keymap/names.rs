// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The names actions have in the configuration and the key reference.

use crate::keys::Action;

macro_rules! named {
    ($($action:ident => $name:literal,)*) => {
        /// The name of a bindable action; `None` for an action no key binds
        /// (one a mouse or the program raises).
        #[must_use]
        pub fn action_name(action: &Action) -> Option<&'static str> {
            match action {
                $(Action::$action => Some($name),)*
                _ => None,
            }
        }

        /// The bindable action named `name`.
        #[must_use]
        pub fn action_from_name(name: &str) -> Option<Action> {
            match name {
                $($name => Some(Action::$action),)*
                _ => None,
            }
        }

        /// Every bindable action.
        #[cfg(test)]
        pub const ALL: &[Action] = &[$(Action::$action,)*];
    };
}

named! {
    ActivateActivity => "activate_activity",
    ActivateChatItem => "activate_chat_item",
    ActivityNavDown => "activity_nav_down",
    ActivityNavUp => "activity_nav_up",
    CancelRunningTool => "cancel_running_tool",
    ChatHighlightDown => "chat_highlight_down",
    ChatHighlightUp => "chat_highlight_up",
    CollapseChatItem => "collapse_chat_item",
    CompletionCancel => "completion_cancel",
    CompletionNext => "completion_next",
    CompletionPrev => "completion_prev",
    CompletionSelect => "completion_select",
    CopyAll => "copy_all",
    CopySegment => "copy_segment",
    CycleMode => "cycle_mode",
    DeleteChatSegment => "delete_chat_segment",
    DeleteQueuedMessage => "delete_queued_message",
    EditMessageAtCursor => "edit_message_at_cursor",
    EditMessageCancel => "edit_message_cancel",
    EditMessageConfirm => "edit_message_confirm",
    ExpandChatItem => "expand_chat_item",
    FocusActivity => "focus_activity",
    FocusInput => "focus_input",
    FocusQueue => "focus_queue",
    ForceSubmitQueuedMessage => "force_submit_queued_message",
    Help => "help",
    InputBackspace => "input_backspace",
    InputDelete => "input_delete",
    InputDeleteToEnd => "input_delete_to_end",
    InputDeleteToStart => "input_delete_to_start",
    InputEscape => "input_escape",
    InputHistoryDown => "input_history_down",
    InputHistoryUp => "input_history_up",
    InputMoveCursorLeft => "input_move_cursor_left",
    InputMoveCursorRight => "input_move_cursor_right",
    InputMoveLineDown => "input_move_line_down",
    InputMoveLineEnd => "input_move_line_end",
    InputMoveLineStart => "input_move_line_start",
    InputMoveLineUp => "input_move_line_up",
    InputMoveWordLeft => "input_move_word_left",
    InputMoveWordRight => "input_move_word_right",
    InputNewline => "input_newline",
    InputPageDown => "input_page_down",
    InputPageUp => "input_page_up",
    InterruptAgent => "interrupt_agent",
    LeaveActivity => "leave_activity",
    LeaveInsert => "leave_insert",
    NavDown => "nav_down",
    NavLeft => "nav_left",
    NavRight => "nav_right",
    NavUp => "nav_up",
    OpenChatItem => "open_chat_item",
    OpenLibrary => "open_library",
    OpenPager => "open_pager",
    QueueEditSelected => "queue_edit_selected",
    QueueNavDown => "queue_nav_down",
    QueueNavUp => "queue_nav_up",
    QueueSubmitSelected => "queue_submit_selected",
    RemoveChatSegment => "remove_chat_segment",
    RerunFromSegment => "rerun_from_segment",
    ResizeInputGrow => "resize_input_grow",
    ResizeInputShrink => "resize_input_shrink",
    ScrollBottom => "scroll_bottom",
    ScrollDown => "scroll_down",
    ScrollFullPageDown => "scroll_full_page_down",
    ScrollFullPageUp => "scroll_full_page_up",
    ScrollPageDown => "scroll_page_down",
    ScrollPageUp => "scroll_page_up",
    ScrollTop => "scroll_top",
    ScrollUp => "scroll_up",
    SearchBackspace => "search_backspace",
    SearchClose => "search_close",
    SearchNextMatch => "search_next_match",
    SearchOpen => "search_open",
    SearchPrevMatch => "search_prev_match",
    SessionPickerClose => "session_picker_close",
    SessionPickerNext => "session_picker_next",
    SessionPickerPrev => "session_picker_prev",
    SessionPickerSelect => "session_picker_select",
    ShowChatHelp => "show_chat_help",
    Submit => "submit",
    SubmitBufferToAgent => "submit_buffer_to_agent",
    ToggleActivity => "toggle_activity",
    ToggleChatItem => "toggle_chat_item",
    ToggleVoice => "toggle_voice",
}
