// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The names actions have in the configuration and the key reference.

use crate::keys::Action;

/// The names of `ChooseOption(n)`, by `n` (0 names nothing).
const CHOOSE: &[&str] = &[
    "",
    "choose_option_1",
    "choose_option_2",
    "choose_option_3",
    "choose_option_4",
    "choose_option_5",
    "choose_option_6",
    "choose_option_7",
    "choose_option_8",
    "choose_option_9",
];

/// The names of `GoToTab(n)`, by `n` (0 names nothing).
const GO_TO_TAB: &[&str] = &[
    "",
    "go_to_tab_1",
    "go_to_tab_2",
    "go_to_tab_3",
    "go_to_tab_4",
    "go_to_tab_5",
    "go_to_tab_6",
    "go_to_tab_7",
    "go_to_tab_8",
    "go_to_tab_9",
];

/// The number of an action named in `names`, from 1.
fn numbered(names: &[&str], name: &str) -> Option<u8> {
    names
        .iter()
        .position(|n| *n == name)
        .filter(|n| *n > 0)
        .and_then(|n| u8::try_from(n).ok())
}

macro_rules! named {
    ($($action:ident => $name:literal,)*) => {
        /// The name of a bindable action; `None` for an action no key binds
        /// (one a mouse or the program raises).
        #[must_use]
        pub fn action_name(action: &Action) -> Option<&'static str> {
            match action {
                $(Action::$action => Some($name),)*
                Action::ChooseOption(n) => CHOOSE.get(usize::from(*n)).copied(),
                Action::GoToTab(n) => GO_TO_TAB.get(usize::from(*n)).copied(),
                _ => None,
            }
        }

        /// The bindable action named `name`.
        #[must_use]
        pub fn action_from_name(name: &str) -> Option<Action> {
            match name {
                $($name => Some(Action::$action),)*
                // Names a person's overrides may still use (SL-SPEC-012
                // KEYW-2): in the input box a taller pane is a taller input.
                "resize_input_grow" => Some(Action::PaneTaller),
                "resize_input_shrink" => Some(Action::PaneShorter),
                other => numbered(CHOOSE, other)
                    .map(Action::ChooseOption)
                    .or_else(|| numbered(GO_TO_TAB, other).map(Action::GoToTab)),
            }
        }

        /// Every bindable action.
        #[cfg(test)]
        pub const ALL: &[Action] = &[
            $(Action::$action,)*
            Action::ChooseOption(1), Action::ChooseOption(2), Action::ChooseOption(3),
            Action::ChooseOption(4), Action::ChooseOption(5), Action::ChooseOption(6),
            Action::ChooseOption(7), Action::ChooseOption(8), Action::ChooseOption(9),
            Action::GoToTab(1), Action::GoToTab(2), Action::GoToTab(3),
            Action::GoToTab(4), Action::GoToTab(5), Action::GoToTab(6),
            Action::GoToTab(7), Action::GoToTab(8), Action::GoToTab(9),
        ];
    };
}

named! {
    OpenPalette => "open_palette",
    OpenChanges => "open_changes",
    ChangesNextHunk => "changes_next_hunk",
    ChangesPrevHunk => "changes_prev_hunk",
    ChangesComment => "changes_comment",
    ChangesMarkReviewed => "changes_mark_reviewed",
    ChangesOpenInEditor => "changes_open_in_editor",
    OpenWork => "open_work",
    WorkSteer => "work_steer",
    WorkCancel => "work_cancel",
    WorkOpenAgent => "work_open_agent",
    WorkGoal => "work_goal",
    WorkPlay => "work_play",
    WorkRetry => "work_retry",
    WorkDone => "work_done",
    WorkSkip => "work_skip",
    WorkRerun => "work_rerun",
    WorkKeep => "work_keep",
    WorkStopStep => "work_stop_step",
    WorkCopyYaml => "work_copy_yaml",
    WorkSave => "work_save",
    WorkSaveTemplate => "work_save_template",
    WorkClose => "work_close",
    WorkEdit => "work_edit",
    WorkMakeGeneric => "work_make_generic",
    OpenAttention => "open_attention",
    AttentionGoTo => "attention_go_to",
    OpenRecord => "open_record",
    PagerClose => "pager_close",
    PagerCopy => "pager_copy",
    PagerLineDown => "pager_line_down",
    PagerLineUp => "pager_line_up",
    PagerHalfDown => "pager_half_down",
    PagerHalfUp => "pager_half_up",
    PagerPageDown => "pager_page_down",
    PagerPageUp => "pager_page_up",
    PagerTop => "pager_top",
    PagerBottom => "pager_bottom",
    PagerSearch => "pager_search",
    PagerSearchBackward => "pager_search_backward",
    PagerNext => "pager_next",
    PagerPrev => "pager_prev",
    ModalCancel => "modal_cancel",
    ModalConfirm => "modal_confirm",
    ModalUp => "modal_up",
    ModalDown => "modal_down",
    ModalSelect => "modal_select",
    ModalAccept => "modal_accept",
    ModalToggle => "modal_toggle",
    ActivateChatItem => "activate_chat_item",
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
    LeaveInsert => "leave_insert",
    NavDown => "nav_down",
    FocusNextPane => "focus_next_pane",
    FocusPrevPane => "focus_prev_pane",
    FocusLastPane => "focus_last_pane",
    SplitStacked => "split_stacked",
    SplitBeside => "split_beside",
    ClosePane => "close_pane",
    OnlyPane => "only_pane",
    ZoomPane => "zoom_pane",
    EqualisePanes => "equalise_panes",
    PaneTaller => "pane_taller",
    PaneShorter => "pane_shorter",
    PaneWider => "pane_wider",
    PaneNarrower => "pane_narrower",
    ResizeMode => "resize_mode",
    ResizeModeEnd => "resize_mode_end",
    SwapPane => "swap_pane",
    RotatePanes => "rotate_panes",
    RotatePanesBack => "rotate_panes_back",
    MovePaneFarLeft => "move_pane_far_left",
    MovePaneFarBottom => "move_pane_far_bottom",
    MovePaneFarTop => "move_pane_far_top",
    MovePaneFarRight => "move_pane_far_right",
    NewTab => "new_tab",
    PaneToNewTab => "move_pane_to_new_tab",
    NextTab => "next_tab",
    PrevTab => "previous_tab",
    PinPane => "pin_pane",
    OpenMenu => "open_menu",
    ResultDown => "result_down",
    ResultUp => "result_up",
    ResultHalfDown => "result_half_down",
    ResultHalfUp => "result_half_up",
    ResultTop => "result_top",
    ResultBottom => "result_bottom",
    ResultLeave => "result_leave",
    ResultCopy => "result_copy",
    SelectChars => "select_chars",
    SelectLines => "select_lines",
    SelectLeft => "select_left",
    SelectRight => "select_right",
    SelectUp => "select_up",
    SelectDown => "select_down",
    SelectWordNext => "select_word_next",
    SelectWordBack => "select_word_back",
    SelectLineStart => "select_line_start",
    SelectLineEnd => "select_line_end",
    SelectTop => "select_top",
    SelectBottom => "select_bottom",
    SelectHalfDown => "select_half_down",
    SelectHalfUp => "select_half_up",
    SelectCopy => "select_copy",
    Attach => "attach",
    FilesComplete => "files_complete",
    FilesHidden => "files_hidden",
    LibraryShowHere => "library_show_here",
    NextLayout => "next_layout",
    SaveLayout => "save_layout",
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
    LibrarySearch => "library_search",
    LibraryFilter => "library_filter",
    LibraryHere => "library_here",
    LibraryMark => "library_mark",
    LibraryRename => "library_rename",
    LibraryLabel => "library_label",
    LibraryFork => "library_fork",
    LibraryDelete => "library_delete",
    LibraryArchive => "library_archive",
    ShowChatHelp => "show_chat_help",
    Submit => "submit",
    SubmitBufferToAgent => "submit_buffer_to_agent",
    ToggleChatItem => "toggle_chat_item",
    ToggleVoice => "toggle_voice",
}
