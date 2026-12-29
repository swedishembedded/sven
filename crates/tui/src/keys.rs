// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

/// All logical actions the TUI can perform. Which keys raise them is the key
/// map's ([`crate::keymap`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    // Navigation
    FocusInput,
    /// Leave the input box for the conversation, keeping its text (Esc in
    /// the vim profile's insert mode).
    LeaveInsert,
    /// Open the session library.
    OpenLibrary,
    /// Open the command palette: every action, command and view, filtered
    /// by typing.
    OpenPalette,
    /// Open the changes view: the files the conversation changed, by hunk.
    OpenChanges,
    /// The changes view: the next hunk of the file.
    ChangesNextHunk,
    /// The changes view: the previous hunk of the file.
    ChangesPrevHunk,
    /// The changes view: write a message about the hunk's lines.
    ChangesComment,
    /// The changes view: mark the file reviewed.
    ChangesMarkReviewed,
    /// The changes view: open the file in the person's editor at the hunk.
    ChangesOpenInEditor,
    /// Open the work view: the runs, steps, attempts, gates and agents.
    OpenWork,
    /// The work view: steer the selected work.
    WorkSteer,
    /// The work view: stop the selected work.
    WorkCancel,
    /// The work view: change the goal.
    WorkGoal,
    /// The work view: show the selected agent's own session.
    WorkOpenAgent,
    /// The work view: play the loop, or pause it.
    WorkPlay,
    /// The work view: try the selected step again.
    WorkRetry,
    /// The work view: mark the selected step done.
    WorkDone,
    /// The work view: skip the selected step.
    WorkSkip,
    /// The work view: run the selected step again.
    WorkRerun,
    /// The work view: leave a stale step as it is.
    WorkKeep,
    /// The work view: stop here: block the running step.
    WorkStopStep,
    /// The work view: copy the loop as YAML.
    WorkCopyYaml,
    /// The work view: save the loop.
    WorkSave,
    /// The work view: save the loop as a template.
    WorkSaveTemplate,
    /// The work view: remove the loop from the conversation.
    WorkClose,
    /// The work view: change the selected step: tell sven.
    WorkEdit,
    /// The work view: ask sven to make the loop generic, to save it as a template.
    WorkMakeGeneric,
    /// Open the attention view: what waits for the person in every open
    /// conversation.
    OpenAttention,
    /// The attention view: go to the selected item's conversation.
    AttentionGoTo,
    /// Open the activity view: the journal entries and live frames.
    OpenRecord,
    /// Navigate to the pane above the current one (Ctrl+w k).
    NavUp,
    /// Navigate to the pane below the current one (Ctrl+w j).
    NavDown,
    /// Navigate to the pane to the left of the current one (Ctrl+w h).
    NavLeft,
    /// Navigate to the pane to the right of the current one (Ctrl+w l).
    NavRight,

    // The window commands (SL-SPEC-012 section 8).
    /// Focus the next pane in reading order, around the end (Ctrl+w w).
    FocusNextPane,
    /// Focus the previous pane in reading order (Ctrl+w W).
    FocusPrevPane,
    /// Focus the pane that had focus before this one (Ctrl+w p).
    FocusLastPane,
    /// Split the pane in focus: a second view of its kind below (Ctrl+w s).
    SplitStacked,
    /// Split the pane in focus: a second view of its kind beside (Ctrl+w v).
    SplitBeside,
    /// Close the pane in focus (Ctrl+w c, Ctrl+w q).
    ClosePane,
    /// Close every other pane of the tab (Ctrl+w o).
    OnlyPane,
    /// Draw the pane in focus alone, or end that (Ctrl+w z).
    ZoomPane,
    /// Give every pane of every split the same share (Ctrl+w =).
    EqualisePanes,
    /// Make the pane in focus taller, shorter, wider or narrower by a step;
    /// in the input box, taller and shorter resize the input box (WIN-9).
    PaneTaller,
    PaneShorter,
    PaneWider,
    PaneNarrower,
    /// Start the resize mode for the pane in focus (Ctrl+w e), and end it.
    ResizeMode,
    ResizeModeEnd,
    /// Exchange the pane with the next one of its split (Ctrl+w x).
    SwapPane,
    /// Move the panes of the split one place on, or back (Ctrl+w r, R).
    RotatePanes,
    RotatePanesBack,
    /// Move the pane to the far edge: left, bottom, top, right (Ctrl+w H J K L).
    MovePaneFarLeft,
    MovePaneFarBottom,
    MovePaneFarTop,
    MovePaneFarRight,
    /// A new tab with a second view like the one in focus (Ctrl+w t).
    NewTab,
    /// Move the pane in focus out of its tab into a new tab (Ctrl+w T).
    PaneToNewTab,
    /// Show the next tab, or the previous, around the end (Ctrl+w g t, g T).
    NextTab,
    PrevTab,
    /// Show tab `n`, from 1 (Ctrl+w 1 to Ctrl+w 9).
    GoToTab(u8),
    /// Pin the pane in focus, so it keeps what it shows, or unpin it
    /// (Ctrl+w f).
    PinPane,
    /// The library: show the chosen conversation in the chat pane one came
    /// from, not beside it (`e`, OPEN-7).
    LibraryShowHere,
    /// The menu of what the cursor of the pane in focus is on
    /// (Shift+F10, `m` in the chat).
    OpenMenu,
    /// The box of a long tool result (SL-SPEC-012 TBX-3): scroll it by a
    /// line, by half a box, to its ends; leave it; copy the whole result.
    ResultDown,
    ResultUp,
    ResultHalfDown,
    ResultHalfUp,
    ResultTop,
    ResultBottom,
    ResultLeave,
    ResultCopy,
    /// Selection by keys (SL-SPEC-012 VIS-1): start one by characters or
    /// by lines at the cursor, move its end, copy it and end it.
    SelectChars,
    SelectLines,
    SelectLeft,
    SelectRight,
    SelectUp,
    SelectDown,
    SelectWordNext,
    SelectWordBack,
    SelectLineStart,
    SelectLineEnd,
    SelectTop,
    SelectBottom,
    SelectHalfDown,
    SelectHalfUp,
    SelectCopy,
    /// The attachment picker of the chat in use (ATT-1).
    Attach,
    /// The file dialog: complete the name line; show hidden entries.
    FilesComplete,
    FilesHidden,
    /// The wheel over the box on line `abs_line` of the chat (TBX-2).
    ResultWheel {
        abs_line: usize,
        down: bool,
    },
    /// Apply the next named layout to the tab (Ctrl+w Space).
    NextLayout,
    /// Show the tab's arrangement as configuration, to save as a layout.
    SaveLayout,

    // Scrolling (in chat pane)
    ScrollUp,
    ScrollDown,
    /// Move the chat highlight to the next segment (j when chat has focus).
    ChatHighlightDown,
    /// Move the chat highlight to the previous segment (k when chat has focus).
    ChatHighlightUp,
    /// Show the chat shortcuts help modal (Enter when chat has focus).
    ShowChatHelp,
    ScrollPageUp,
    ScrollPageDown,
    /// PgUp/PgDn: scroll the chat pane a full page, regardless of which pane
    /// has focus (distinct from `ScrollPageUp`/`ScrollPageDown`'s vim-style
    /// half-page `Ctrl+u`/`Ctrl+d`).
    ScrollFullPageUp,
    ScrollFullPageDown,
    ScrollTop,
    ScrollBottom,

    // Search
    SearchOpen,
    SearchClose,
    SearchNextMatch,
    SearchPrevMatch,
    SearchInput(char),
    SearchBackspace,

    // Input
    InputChar(char),
    InputNewline,
    /// ESC while focused on the input pane (not in a completion overlay).
    /// Cancels an ongoing edit when one is active; otherwise clears the input
    /// buffer, attachments, and resets scroll/history navigation state.
    InputEscape,
    InputBackspace,
    InputDelete,
    InputMoveCursorLeft,
    InputMoveCursorRight,
    InputMoveWordLeft,
    InputMoveWordRight,
    InputMoveLineStart,
    InputMoveLineEnd,
    /// Move cursor up one visual row; when already on the first row, cycle to older history.
    InputMoveLineUp,
    /// Move cursor down one visual row; when already on the last row, cycle to newer history.
    InputMoveLineDown,
    InputPageUp,
    InputPageDown,
    InputDeleteToEnd,
    InputDeleteToStart,
    /// Navigate backwards through input history (older messages). Ctrl+Up always jumps.
    InputHistoryUp,
    /// Navigate forwards through input history (newer messages). Ctrl+Down always jumps.
    InputHistoryDown,
    Submit,

    // Agent
    InterruptAgent,
    /// Stop the tool call started last, of those running; the turn goes on.
    CancelRunningTool,
    CycleMode,

    // Edit message (inline edit mode)
    EditMessageAtCursor,
    EditMessageConfirm,
    EditMessageCancel,
    /// Delete the currently selected queued message.
    DeleteQueuedMessage,
    /// Truncate chat history from the focused segment onward (chat pane, `d`).
    DeleteChatSegment,
    /// Remove only the focused segment (and its paired ToolCall/Result if applicable).
    RemoveChatSegment,
    /// Truncate to just before the focused segment and re-submit to the agent.
    RerunFromSegment,
    /// Focus the queue panel (shown above the input when there are queued messages).
    FocusQueue,
    /// Navigate the queue panel selection up.
    QueueNavUp,
    /// Navigate the queue panel selection down.
    QueueNavDown,
    /// Start editing the currently selected queued message.
    QueueEditSelected,
    /// Submit the selected queued message immediately, even if the agent is busy.
    ForceSubmitQueuedMessage,
    /// Submit the selected queued message when the agent is idle.
    QueueSubmitSelected,

    // Input pane resize
    /// Grow the input pane by one row.
    ResizeInputGrow,
    /// Shrink the input pane by one row.
    ResizeInputShrink,

    /// Start or stop dictating into the input (Ctrl+G in the input pane).
    ToggleVoice,

    // Buffer submit (Neovim integration)
    SubmitBufferToAgent,

    // Completion overlay
    CompletionNext,
    CompletionPrev,
    CompletionSelect,
    CompletionCancel,

    // App
    Help,
    OpenPager,

    // Clipboard
    /// Copy the focused segment's text to the system clipboard (y in chat pane).
    CopySegment,
    /// Copy all chat content to the system clipboard (Y in chat pane).
    CopyAll,

    /// Expand or collapse the highlighted chat item (Space, a click).
    ToggleChatItem,
    /// Expand the highlighted item; on an expanded run, step into it (l, →).
    ExpandChatItem,
    /// Collapse the highlighted item, or the run it is in (h, ←).
    CollapseChatItem,
    /// Open the highlighted item in full in the viewer (o).
    OpenChatItem,
    /// Enter on the highlighted item: edit a message, expand anything else.
    ActivateChatItem,

    // The full-screen viewer and the inspector
    PagerClose,
    /// Copy the text the viewer carries (a link), when it carries one.
    PagerCopy,
    PagerLineDown,
    PagerLineUp,
    PagerHalfDown,
    PagerHalfUp,
    PagerPageDown,
    PagerPageUp,
    PagerTop,
    PagerBottom,
    PagerSearch,
    PagerSearchBackward,
    PagerNext,
    PagerPrev,

    // A question or a confirmation over everything
    /// Close it, or leave the text being written.
    ModalCancel,
    /// Take the focused choice, or end writing the text.
    ModalConfirm,
    ModalUp,
    ModalDown,
    /// Select the focused option among several.
    ModalSelect,
    /// Accept a question that asks to open a page.
    ModalAccept,
    /// Move to the other button.
    ModalToggle,
    /// Choose option `n` (from 1) of the question.
    ChooseOption(u8),

    // Session picker (`/resume`)
    /// Navigate down in the session picker list.
    SessionPickerNext,
    /// Navigate up in the session picker list.
    SessionPickerPrev,
    /// Reload the selected session and close the picker (Enter).
    SessionPickerSelect,
    /// Close the session picker without switching (Esc).
    SessionPickerClose,
    /// The library: search the conversations.
    LibrarySearch,
    /// The library: the next state filter.
    LibraryFilter,
    /// The library: show only this directory's conversations, or all.
    LibraryHere,
    /// The library: mark or unmark the selected conversation.
    LibraryMark,
    /// The library: rename the selected conversation.
    LibraryRename,
    /// The library: label the selected or marked conversations.
    LibraryLabel,
    /// The library: fork the selected conversation.
    LibraryFork,
    /// The library: delete the selected or marked conversations.
    LibraryDelete,
    /// The library: archive the conversation, or take it out of the archive.
    LibraryArchive,

    // ── Mouse-originated actions ──────────────────────────────────────────────
    // These are produced by `App::mouse_to_action` and dispatched like any
    // keyboard action so that all state mutations live in `dispatch.rs`.
    /// Click on a row in the queue panel.
    QueueClick {
        index: usize,
    },

    /// Click anywhere in the chat content area: when it falls on a
    /// collapsible segment body, it cycles its expand level.
    ChatContentClick {
        abs_line: usize,
    },

    /// Scroll-wheel up while the pointer is over the input pane (moves cursor).
    InputScrollUp,
    /// Scroll-wheel down while the pointer is over the input pane (moves cursor).
    InputScrollDown,

    /// Scroll-wheel up while Neovim bridge is active (forwarded as `<C-y>`).
    NvimScrollUp,
    /// Scroll-wheel down while Neovim bridge is active (forwarded as `<C-e>`).
    NvimScrollDown,
}
