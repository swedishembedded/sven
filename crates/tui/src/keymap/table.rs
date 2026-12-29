// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Every key binding of the terminal, in one table (SL-SPEC-004 KEY-1).
//!
//! A row is a scope, a key sequence, an action, the profiles it belongs to
//! and a line of help. The matcher, the help overlay and the key reference
//! (`docs/reference/keys.md`) are all read from here; no other code binds a
//! key.

use super::{Only, Row, Scope};
use crate::keys::Action;

use Only::{Both, Cua, Vim};
use Scope::{
    Attention, Changes, Chat, Completion, Confirm, Edit, Files, Global, Input, Menu, Pager,
    Palette, Picker, PickerText, Question, QuestionText, Queue, Resize, Result, Search, Select,
    Work,
};

macro_rules! rows {
    ($($scope:ident $keys:literal $action:ident $(($arg:literal))? $only:ident $help:literal;)*) => {
        &[$(Row { scope: $scope, keys: $keys, action: Action::$action $(($arg))?, only: $only, help: $help }),*]
    };
}

/// The bindings, grouped by scope.
pub const ROWS: &[Row] = rows! {
    // Everywhere but an edit box.
    Global "C-w k" NavUp Both "focus the pane above";
    Global "C-w <Up>" NavUp Both "focus the pane above";
    Global "C-w j" NavDown Both "focus the pane below";
    Global "C-w <Down>" NavDown Both "focus the pane below";
    Global "C-w h" NavLeft Both "focus the pane to the left";
    Global "C-w <Left>" NavLeft Both "focus the pane to the left";
    Global "C-w l" NavRight Both "focus the pane to the right";
    Global "C-w <Right>" NavRight Both "focus the pane to the right";
    Global "C-w w" FocusNextPane Both "focus the next pane";
    Global "C-w W" FocusPrevPane Both "focus the previous pane";
    Global "C-w p" FocusLastPane Both "focus the pane that had focus before";
    Global "C-w s" SplitStacked Both "split the pane: a second view of it below";
    Global "C-w v" SplitBeside Both "split the pane: a second view of it beside";
    Global "C-w c" ClosePane Both "close the pane";
    Global "C-w q" ClosePane Both "close the pane";
    Global "C-w o" OnlyPane Both "close every other pane";
    Global "C-w z" ZoomPane Both "the pane alone, or back";
    Global "C-w =" EqualisePanes Both "give every pane the same room";
    Global "C-w +" PaneTaller Both "a taller pane; in the input box, a taller input box";
    Global "C-w -" PaneShorter Both "a shorter pane; in the input box, a shorter input box";
    Global "C-w >" PaneWider Both "a wider pane";
    Global "C-w <" PaneNarrower Both "a narrower pane";
    Global "C-w e" ResizeMode Both "resize the pane with h j k l or the arrows until Esc";
    Global "C-w x" SwapPane Both "exchange the pane with the next one";
    Global "C-w r" RotatePanes Both "move the panes one place on";
    Global "C-w R" RotatePanesBack Both "move the panes one place back";
    Global "C-w H" MovePaneFarLeft Both "move the pane to the far left";
    Global "C-w J" MovePaneFarBottom Both "move the pane to the bottom";
    Global "C-w K" MovePaneFarTop Both "move the pane to the top";
    Global "C-w L" MovePaneFarRight Both "move the pane to the far right";
    Global "C-w t" NewTab Both "a new tab with a second view like the one in focus";
    Global "C-w T" PaneToNewTab Both "move the pane to a new tab of its own";
    Global "C-w g t" NextTab Both "show the next tab";
    Global "C-w g T" PrevTab Both "show the previous tab";
    Global "C-w <Space>" NextLayout Both "arrange the tab as the next layout";
    Global "C-w S" SaveLayout Both "show the tab's arrangement, to save as a layout";
    Global "C-w f" PinPane Both "pin the pane: it keeps what it shows; or unpin it";
    Global "C-w 1" GoToTab(1) Both "show tab 1";
    Global "C-w 2" GoToTab(2) Both "show tab 2";
    Global "C-w 3" GoToTab(3) Both "show tab 3";
    Global "C-w 4" GoToTab(4) Both "show tab 4";
    Global "C-w 5" GoToTab(5) Both "show tab 5";
    Global "C-w 6" GoToTab(6) Both "show tab 6";
    Global "C-w 7" GoToTab(7) Both "show tab 7";
    Global "C-w 8" GoToTab(8) Both "show tab 8";
    Global "C-w 9" GoToTab(9) Both "show tab 9";
    Global "C-w a" OpenWork Both "the work view: the agents among the runs (where the agents panel was)";
    Input "C-o" Attach Both "attach a file, or what you have on the service";
    Chat "<Space> f" Attach Vim "attach a file, or what you have on the service";
    Global "S-<F10>" OpenMenu Both "the menu of what the cursor is on";
    Global "<F1>" Help Both "show every key";
    Global "<F4>" CycleMode Both "switch the agent mode";
    Global "C-t" OpenPager Both "open the conversation in the viewer";
    Global "C-r" OpenLibrary Both "open the session library";
    Global "C-p" OpenPalette Both "the command palette: every action, command and view";
    Global "<F6>" OpenChanges Both "the changes view: the files the conversation changed";
    Global "<F7>" OpenWork Both "the work view: runs, steps, attempts, gates and agents";
    Global "<F9>" OpenAttention Both "the attention view: what waits for you in every conversation";
    Global "<F12>" OpenRecord Both "the activity view: the journal entries and live frames, with their ids";

    // The resize mode of a pane (SL-SPEC-012 WIN-9a): in force alone.
    Resize "h" PaneNarrower Both "move the border left";
    Resize "<Left>" PaneNarrower Both "move the border left";
    Resize "l" PaneWider Both "move the border right";
    Resize "<Right>" PaneWider Both "move the border right";
    Resize "k" PaneShorter Both "move the border up";
    Resize "<Up>" PaneShorter Both "move the border up";
    Resize "j" PaneTaller Both "move the border down";
    Resize "<Down>" PaneTaller Both "move the border down";
    Resize "<Esc>" ResizeModeEnd Both "end the resize mode";
    Resize "<Enter>" ResizeModeEnd Both "end the resize mode";
    Resize "q" ResizeModeEnd Both "end the resize mode";

    // The conversation's page keys, wherever the chat has focus: a view
    // in another pane has page keys of its own (SL-SPEC-012 KEYW-4).
    Chat "<PgUp>" ScrollFullPageUp Both "scroll the conversation a page up";
    Chat "<PgDn>" ScrollFullPageDown Both "scroll the conversation a page down";
    Input "<PgUp>" ScrollFullPageUp Both "scroll the conversation a page up";
    Input "<PgDn>" ScrollFullPageDown Both "scroll the conversation a page down";
    Queue "<PgUp>" ScrollFullPageUp Both "scroll the conversation a page up";
    Queue "<PgDn>" ScrollFullPageDown Both "scroll the conversation a page down";
    Search "<PgUp>" ScrollFullPageUp Both "scroll the conversation a page up";
    Search "<PgDn>" ScrollFullPageDown Both "scroll the conversation a page down";

    // The input box: insert mode in the vim profile.
    Input "<Enter>" Submit Both "send the message";
    Input "A-<Enter>" InputNewline Both "insert a newline";
    Input "S-<Enter>" InputNewline Both "insert a newline (a terminal with the Kitty keyboard protocol)";
    Input "C-<Enter>" InputNewline Both "insert a newline (a terminal with the Kitty keyboard protocol)";
    Input "C-j" InputNewline Both "insert a newline";
    Input "<Esc>" LeaveInsert Vim "leave the input box for the conversation, keeping the text";
    Input "<Esc>" InputEscape Cua "cancel the edit, or clear the input box";
    Input "C-c" InterruptAgent Both "stop the agent";
    Input "C-x" CancelRunningTool Both "stop the tool call started last; the turn goes on";
    Input "C-u" InputDeleteToStart Both "delete to the start of the line";
    Input "C-k" InputDeleteToEnd Both "delete to the end of the line";
    Input "C-g" ToggleVoice Both "start or stop dictation";
    Input "C-<Up>" InputHistoryUp Both "an older message you sent";
    Input "C-<Down>" InputHistoryDown Both "a newer message you sent";
    Input "<Tab>" CompletionNext Both "complete";
    Input "<BackTab>" CompletionPrev Both "complete, backwards";
    Input "<BS>" InputBackspace Both "delete the character before the cursor";
    Input "<Del>" InputDelete Both "delete the character under the cursor";
    Input "C-<Left>" InputMoveWordLeft Both "a word left";
    Input "C-<Right>" InputMoveWordRight Both "a word right";
    Input "<Left>" InputMoveCursorLeft Both "a character left";
    Input "<Right>" InputMoveCursorRight Both "a character right";
    Input "<Up>" InputMoveLineUp Both "a line up; on the first line, an older message";
    Input "<Down>" InputMoveLineDown Both "a line down; on the last line, a newer message";
    Input "A-<PgUp>" InputPageUp Both "a page up in the input box";
    Input "A-<PgDn>" InputPageDown Both "a page down in the input box";
    Input "<Home>" InputMoveLineStart Both "the start of the line";
    Input "<End>" InputMoveLineEnd Both "the end of the line";

    // The completion menu over the input box.
    Completion "<Enter>" CompletionSelect Both "take the highlighted completion";
    Completion "<Esc>" CompletionCancel Both "close the menu";
    Completion "<Down>" CompletionNext Both "the next completion";
    Completion "<Tab>" CompletionNext Both "the next completion";
    Completion "<Up>" CompletionPrev Both "the previous completion";
    Completion "<BackTab>" CompletionPrev Both "the previous completion";

    // The conversation: normal mode in the vim profile.
    Chat "<Space> p" OpenPalette Vim "the command palette";
    Chat "<Space> c" OpenChanges Vim "the changes view";
    Chat "<Space> w" OpenWork Vim "the work view";
    Chat "<Space> a" OpenAttention Vim "the attention view";
    Chat "<Space> j" OpenRecord Vim "the activity view";
    Chat "<Space> r" OpenLibrary Vim "the session library";
    Chat "i" FocusInput Vim "write in the input box";
    Chat "a" FocusInput Vim "write in the input box";
    Chat "<Esc>" FocusInput Cua "write in the input box";
    Chat "C-c" InterruptAgent Both "stop the agent";
    Chat "k" ChatHighlightUp Vim "the previous entry";
    Chat "j" ChatHighlightDown Vim "the next entry";
    Chat "<Up>" ChatHighlightUp Both "the previous entry";
    Chat "<Down>" ChatHighlightDown Both "the next entry";
    Chat "<Enter>" ActivateChatItem Both "edit a message; expand anything else";
    Chat "l" ExpandChatItem Vim "expand; into an expanded run or a result's box";
    Chat "h" CollapseChatItem Vim "collapse; out of a run";
    Chat "<Right>" ExpandChatItem Both "expand; into an expanded run or a result's box";

    // Selection by keys starts in the views that show text (VIS-1).
    Work "v" SelectChars Vim "select text from the cursor";
    Work "V" SelectLines Vim "select whole lines from the cursor";
    Work "A-v" SelectChars Cua "select text from the cursor";
    Work "A-V" SelectLines Cua "select whole lines from the cursor";
    Work "S-<Left>" SelectLeft Cua "select a character to the left";
    Work "S-<Right>" SelectRight Cua "select a character to the right";
    Work "S-<Up>" SelectUp Cua "select to the line above";
    Work "S-<Down>" SelectDown Cua "select to the line below";
    Changes "v" SelectChars Vim "select text from the cursor";
    Changes "V" SelectLines Vim "select whole lines from the cursor";
    Changes "A-v" SelectChars Cua "select text from the cursor";
    Changes "A-V" SelectLines Cua "select whole lines from the cursor";
    Changes "S-<Left>" SelectLeft Cua "select a character to the left";
    Changes "S-<Right>" SelectRight Cua "select a character to the right";
    Changes "S-<Up>" SelectUp Cua "select to the line above";
    Changes "S-<Down>" SelectDown Cua "select to the line below";
    Attention "v" SelectChars Vim "select text from the cursor";
    Attention "V" SelectLines Vim "select whole lines from the cursor";
    Attention "A-v" SelectChars Cua "select text from the cursor";
    Attention "A-V" SelectLines Cua "select whole lines from the cursor";
    Attention "S-<Left>" SelectLeft Cua "select a character to the left";
    Attention "S-<Right>" SelectRight Cua "select a character to the right";
    Attention "S-<Up>" SelectUp Cua "select to the line above";
    Attention "S-<Down>" SelectDown Cua "select to the line below";
    Picker "v" SelectChars Vim "select text from the cursor";
    Picker "V" SelectLines Vim "select whole lines from the cursor";
    Picker "A-v" SelectChars Cua "select text from the cursor";
    Picker "A-V" SelectLines Cua "select whole lines from the cursor";
    Picker "S-<Left>" SelectLeft Cua "select a character to the left";
    Picker "S-<Right>" SelectRight Cua "select a character to the right";
    Picker "S-<Up>" SelectUp Cua "select to the line above";
    Picker "S-<Down>" SelectDown Cua "select to the line below";
    Pager "v" SelectChars Vim "select text from the cursor";
    Pager "V" SelectLines Vim "select whole lines from the cursor";
    Pager "A-v" SelectChars Cua "select text from the cursor";
    Pager "A-V" SelectLines Cua "select whole lines from the cursor";
    Pager "S-<Left>" SelectLeft Cua "select a character to the left";
    Pager "S-<Right>" SelectRight Cua "select a character to the right";
    Pager "S-<Up>" SelectUp Cua "select to the line above";
    Pager "S-<Down>" SelectDown Cua "select to the line below";

    // Selection by keys starts in the chat's transcript and in a result's
    // box (VIS-1). Shift with Up and Down keeps scrolling the transcript.
    Chat "v" SelectChars Vim "select text from the highlighted entry";
    Chat "V" SelectLines Vim "select whole lines from the highlighted entry";
    Chat "A-v" SelectChars Cua "select text from the highlighted entry";
    Chat "A-V" SelectLines Cua "select whole lines from the highlighted entry";
    Chat "S-<Left>" SelectLeft Cua "select a character to the left";
    Chat "S-<Right>" SelectRight Cua "select a character to the right";
    Result "v" SelectChars Vim "select text from the box's first shown line";
    Result "V" SelectLines Vim "select whole lines from the box's first shown line";
    Result "A-v" SelectChars Cua "select text from the box's first shown line";
    Result "A-V" SelectLines Cua "select whole lines from the box's first shown line";
    Result "S-<Left>" SelectLeft Cua "select a character to the left";
    Result "S-<Right>" SelectRight Cua "select a character to the right";
    Result "S-<Up>" SelectUp Cua "select to the line above";
    Result "S-<Down>" SelectDown Cua "select to the line below";

    // A selection made by keys (SL-SPEC-012 VIS-1), before the view's scope.
    Select "h" SelectLeft Vim "move the end of the selection left";
    Select "l" SelectRight Vim "move the end of the selection right";
    Select "k" SelectUp Vim "move the end of the selection up";
    Select "j" SelectDown Vim "move the end of the selection down";
    Select "w" SelectWordNext Vim "the end to the next word";
    Select "b" SelectWordBack Vim "the end to the word before";
    Select "0" SelectLineStart Vim "the end to the start of its line";
    Select "$" SelectLineEnd Vim "the end to the end of its line";
    Select "g g" SelectTop Vim "the end to the first line";
    Select "G" SelectBottom Vim "the end to the last line";
    Select "C-d" SelectHalfDown Vim "the end half a page down";
    Select "C-u" SelectHalfUp Vim "the end half a page up";
    Select "y" SelectCopy Vim "copy the selection and end it";
    Select "S-<Left>" SelectLeft Cua "move the end of the selection left";
    Select "S-<Right>" SelectRight Cua "move the end of the selection right";
    Select "S-<Up>" SelectUp Cua "move the end of the selection up";
    Select "S-<Down>" SelectDown Cua "move the end of the selection down";
    Select "C-S-<Right>" SelectWordNext Cua "the end to the next word";
    Select "C-S-<Left>" SelectWordBack Cua "the end to the word before";
    Select "S-<Home>" SelectLineStart Cua "the end to the start of its line";
    Select "S-<End>" SelectLineEnd Cua "the end to the end of its line";
    Select "C-S-<Home>" SelectTop Cua "the end to the first line";
    Select "C-S-<End>" SelectBottom Cua "the end to the last line";
    Select "S-<PgDn>" SelectHalfDown Cua "the end half a page down";
    Select "S-<PgUp>" SelectHalfUp Cua "the end half a page up";
    Select "C-C" SelectCopy Cua "copy the selection and end it";

    // A box of a long tool result (SL-SPEC-012 TBX-3).
    Result "j" ResultDown Vim "scroll the result a line down";
    Result "<Down>" ResultDown Both "scroll the result a line down";
    Result "k" ResultUp Vim "scroll the result a line up";
    Result "<Up>" ResultUp Both "scroll the result a line up";
    Result "C-d" ResultHalfDown Vim "scroll the result half a box down";
    Result "<PgDn>" ResultHalfDown Both "scroll the result half a box down";
    Result "C-u" ResultHalfUp Vim "scroll the result half a box up";
    Result "<PgUp>" ResultHalfUp Both "scroll the result half a box up";
    Result "g g" ResultTop Vim "the result's first line";
    Result "<Home>" ResultTop Both "the result's first line";
    Result "G" ResultBottom Vim "the result's last line";
    Result "<End>" ResultBottom Both "the result's last line";
    Result "h" ResultLeave Vim "leave the box";
    Result "<Left>" ResultLeave Both "leave the box";
    Result "<Esc>" ResultLeave Both "leave the box";
    Result "<Enter>" OpenChatItem Both "open the whole result in the viewer";
    Result "o" OpenChatItem Vim "open the whole result in the viewer";
    Result "y" ResultCopy Vim "copy the whole result";
    Result "A-y" ResultCopy Cua "copy the whole result";
    Chat "<Left>" CollapseChatItem Both "collapse; out of a run";
    Chat "<Tab>" ToggleChatItem Vim "expand or collapse the entry";
    Chat "<Space>" ToggleChatItem Cua "expand or collapse the entry";
    Chat "o" OpenChatItem Vim "open the entry in full in the viewer";
    Chat "C-o" OpenChatItem Cua "open the entry in full in the viewer";
    Chat "K" ScrollUp Vim "scroll a line up";
    Chat "J" ScrollDown Vim "scroll a line down";
    Chat "C-u" ScrollPageUp Vim "scroll half a page up";
    Chat "C-d" ScrollPageDown Vim "scroll half a page down";
    Chat "C-<Up>" ScrollUp Cua "scroll a line up";
    Chat "C-<Down>" ScrollDown Cua "scroll a line down";
    Chat "S-<Up>" ScrollPageUp Cua "scroll half a page up";
    Chat "S-<Down>" ScrollPageDown Cua "scroll half a page down";
    Chat "g g" ScrollTop Vim "the very top";
    Chat "m" OpenMenu Vim "the menu of the highlighted entry";
    Chat "g t" NextTab Vim "show the next tab";
    Chat "g T" PrevTab Vim "show the previous tab";
    Chat "G" ScrollBottom Vim "the very bottom; follow the output";
    Chat "<Home>" ScrollTop Cua "the very top";
    Chat "<End>" ScrollBottom Cua "the very bottom; follow the output";
    Chat "/" SearchOpen Vim "search";
    Chat "C-f" SearchOpen Cua "search";
    Chat "n" SearchNextMatch Vim "the next match";
    Chat "N" SearchPrevMatch Vim "the previous match";
    Chat "<F3>" SearchNextMatch Cua "the next match";
    Chat "S-<F3>" SearchPrevMatch Cua "the previous match";
    Chat "?" ShowChatHelp Vim "the conversation's keys";
    Chat "S-<F1>" ShowChatHelp Cua "the conversation's keys";
    Chat "e" EditMessageAtCursor Vim "edit the message";
    Chat "<F2>" EditMessageAtCursor Both "edit the message";
    Chat "d" DeleteChatSegment Vim "remove the conversation from this entry on";
    Chat "<F8>" DeleteChatSegment Both "remove the conversation from this entry on";
    Chat "x" RemoveChatSegment Vim "remove only this entry";
    Chat "<Del>" RemoveChatSegment Cua "remove only this entry";
    Chat "r" RerunFromSegment Vim "send the conversation again up to this entry";
    Chat "<F5>" RerunFromSegment Cua "send the conversation again up to this entry";
    Chat "y" CopySegment Vim "copy the entry";
    Chat "Y" CopyAll Vim "copy the whole conversation";
    Chat "A-y" CopySegment Cua "copy the entry";
    Chat "A-Y" CopyAll Cua "copy the whole conversation";
    Chat "q" FocusQueue Vim "the queued messages";
    Chat "A-q" FocusQueue Cua "the queued messages";
    Chat "C-<Enter>" SubmitBufferToAgent Both "send the editor buffer to the agent";

    // The queued messages.
    Queue "k" QueueNavUp Vim "the previous message";
    Queue "j" QueueNavDown Vim "the next message";
    Queue "<Up>" QueueNavUp Both "the previous message";
    Queue "<Down>" QueueNavDown Both "the next message";
    Queue "e" QueueEditSelected Both "edit it";
    Queue "<Enter>" ForceSubmitQueuedMessage Both "send it now; the running turn takes it";
    Queue "f" ForceSubmitQueuedMessage Both "send it now; the running turn takes it";
    Queue "s" QueueSubmitSelected Both "send it when the agent is idle";
    Queue "d" DeleteQueuedMessage Vim "delete it";
    Queue "<Del>" DeleteQueuedMessage Both "delete it";
    Queue "<Esc>" FocusInput Both "back to the input box";
    Queue "q" FocusInput Vim "back to the input box";

    // The search bar.
    Search "<Esc>" SearchClose Both "close, staying on the match";
    Search "<Enter>" SearchClose Both "close, staying on the match";
    Search "<BS>" SearchBackspace Both "delete a character";
    Search "<Down>" SearchNextMatch Both "the next match";
    Search "<Up>" SearchPrevMatch Both "the previous match";

    // Editing a message or a queued message.
    Edit "<Enter>" EditMessageConfirm Both "keep the edit";
    Edit "<Esc>" EditMessageCancel Both "drop the edit";
    Edit "A-<Enter>" InputNewline Both "insert a newline";
    Edit "S-<Enter>" InputNewline Both "insert a newline (a terminal with the Kitty keyboard protocol)";
    Edit "C-<Enter>" InputNewline Both "insert a newline (a terminal with the Kitty keyboard protocol)";
    Edit "C-j" InputNewline Both "insert a newline";
    Edit "<BS>" InputBackspace Both "delete the character before the cursor";
    Edit "<Del>" InputDelete Both "delete the character under the cursor";
    Edit "C-<Left>" InputMoveWordLeft Both "a word left";
    Edit "C-<Right>" InputMoveWordRight Both "a word right";
    Edit "<Left>" InputMoveCursorLeft Both "a character left";
    Edit "<Right>" InputMoveCursorRight Both "a character right";
    Edit "<Up>" InputMoveLineUp Both "a line up";
    Edit "<Down>" InputMoveLineDown Both "a line down";
    Edit "<PgUp>" InputPageUp Both "a page up";
    Edit "<PgDn>" InputPageDown Both "a page down";
    Edit "<Home>" InputMoveLineStart Both "the start of the line";
    Edit "<End>" InputMoveLineEnd Both "the end of the line";
    Edit "C-u" InputDeleteToStart Both "delete to the start of the line";
    Edit "C-k" InputDeleteToEnd Both "delete to the end of the line";

    // The session library.
    Picker "<Esc>" SessionPickerClose Both "close";
    Picker "A-q" SessionPickerClose Cua "close";
    Picker "q" SessionPickerClose Vim "close";
    Picker "j" SessionPickerNext Vim "the next session";
    Picker "k" SessionPickerPrev Vim "the previous session";
    Picker "<Down>" SessionPickerNext Both "the next session";
    Picker "<Up>" SessionPickerPrev Both "the previous session";
    Picker "<Enter>" SessionPickerSelect Both "open it in a chat pane beside";
    Picker "e" LibraryShowHere Both "show it in the chat pane you came from";
    Picker "/" LibrarySearch Both "search titles, labels and directories";
    Picker "f" LibraryFilter Both "the next state filter: chats, all chats, needs you, active, completed, archived";
    Picker "h" LibraryHere Both "only this directory's conversations, or all";
    Picker "<Space>" LibraryMark Both "mark or unmark it, to act on many";
    Picker "r" LibraryRename Both "rename it";
    Picker "l" LibraryLabel Both "label it, or add labels to the marked ones";
    Picker "y" LibraryFork Both "fork it: a new conversation with its history";
    Picker "d" LibraryDelete Both "delete it, or the marked ones";
    Picker "a" LibraryArchive Both "archive it, or the marked ones; take an archived one out of the archive";

    // The library's bottom line, while writing in it.
    PickerText "<Esc>" ModalCancel Both "cancel";
    PickerText "<Enter>" ModalConfirm Both "apply";
    PickerText "<BS>" InputBackspace Both "delete a character";

    // The full-screen viewer and the inspector.
    Pager "q" PagerClose Vim "close";
    Pager "<Esc>" PagerClose Both "close";
    Pager "y" PagerCopy Vim "copy its link";
    Pager "A-y" PagerCopy Cua "copy its link";
    Pager "j" PagerLineDown Vim "a line down";
    Pager "k" PagerLineUp Vim "a line up";
    Pager "J" PagerLineDown Vim "a line down";
    Pager "K" PagerLineUp Vim "a line up";
    Pager "C-e" PagerLineDown Vim "a line down";
    Pager "C-y" PagerLineUp Vim "a line up";
    Pager "<Down>" PagerLineDown Both "a line down";
    Pager "<Up>" PagerLineUp Both "a line up";
    Pager "C-d" PagerHalfDown Vim "half a page down";
    Pager "C-u" PagerHalfUp Vim "half a page up";
    Pager "A-<Down>" PagerHalfDown Cua "half a page down";
    Pager "A-<Up>" PagerHalfUp Cua "half a page up";
    Pager "C-f" PagerPageDown Vim "a page down";
    Pager "<Space>" PagerPageDown Both "a page down";
    Pager "<PgDn>" PagerPageDown Both "a page down";
    Pager "<PgUp>" PagerPageUp Both "a page up";
    Pager "g g" PagerTop Vim "the top";
    Pager "G" PagerBottom Vim "the bottom";
    Pager "<Home>" PagerTop Both "the top";
    Pager "<End>" PagerBottom Both "the bottom";
    Pager "/" PagerSearch Vim "search forward";
    Pager "?" PagerSearchBackward Vim "search backward";
    Pager "n" PagerNext Vim "the next match";
    Pager "N" PagerPrev Vim "the previous match";
    Pager "C-f" PagerSearch Cua "search forward";
    Pager "S-<F3>" PagerSearchBackward Cua "search backward";
    Pager "<F3>" PagerNext Cua "the next match";
    Pager "A-<F3>" PagerPrev Cua "the previous match";

    // A question: choosing among its options.
    Question "<Esc>" ModalCancel Both "close it unanswered";
    Question "<Enter>" ModalConfirm Both "answer with the focused option";
    Question "<Up>" ModalUp Both "the previous option; before the first, the previous question";
    Question "<Down>" ModalDown Both "the next option";
    Question "k" ModalUp Vim "the previous option; before the first, the previous question";
    Question "j" ModalDown Vim "the next option";
    Question "<Space>" ModalSelect Both "select the focused option";
    Question "o" ModalAccept Both "open the page the question asks to open";
    Question "1" ChooseOption(1) Both "choose option 1";
    Question "2" ChooseOption(2) Both "choose option 2";
    Question "3" ChooseOption(3) Both "choose option 3";
    Question "4" ChooseOption(4) Both "choose option 4";
    Question "5" ChooseOption(5) Both "choose option 5";
    Question "6" ChooseOption(6) Both "choose option 6";
    Question "7" ChooseOption(7) Both "choose option 7";
    Question "8" ChooseOption(8) Both "choose option 8";
    Question "9" ChooseOption(9) Both "choose option 9";

    // A question: writing an answer of one's own.
    QuestionText "<Esc>" ModalCancel Both "stop writing, keeping the options";
    QuestionText "<Enter>" ModalConfirm Both "end writing";
    QuestionText "<BS>" InputBackspace Both "delete the character before the cursor";
    QuestionText "<Del>" InputDelete Both "delete the character under the cursor";
    QuestionText "<Left>" InputMoveCursorLeft Both "a character left";
    QuestionText "<Right>" InputMoveCursorRight Both "a character right";
    QuestionText "<Home>" InputMoveLineStart Both "the start";
    QuestionText "<End>" InputMoveLineEnd Both "the end";

    // A confirmation.
    Confirm "<Esc>" ModalCancel Both "close it";
    Confirm "<Left>" ModalToggle Both "the other button";
    Confirm "<Right>" ModalToggle Both "the other button";
    Confirm "<Tab>" ModalToggle Both "the other button";
    Confirm "<BackTab>" ModalToggle Both "the other button";
    Confirm "<Enter>" ModalConfirm Both "press the focused button";
    Confirm "<Space>" ModalConfirm Both "press the focused button";

    // The command palette.
    // The file dialog (SL-SPEC-012 FDL-2); characters go to its name line.
    Files "<Esc>" ModalCancel Both "close the dialog";
    Files "<Enter>" ModalConfirm Both "open the folder, or choose the file";
    Files "<Up>" ModalUp Both "the previous entry";
    Files "<Down>" ModalDown Both "the next entry";
    Files "<BS>" InputBackspace Both "delete a character; on an empty line, the folder above";
    Files "<Tab>" FilesComplete Both "complete the name";
    Files "A-." FilesHidden Both "show or hide hidden entries";

    Menu "<Esc>" ModalCancel Both "close the menu";
    Menu "<Enter>" ModalConfirm Both "choose the highlighted entry";
    Menu "<Up>" ModalUp Both "the previous entry";
    Menu "<Down>" ModalDown Both "the next entry";
    Menu "k" ModalUp Both "the previous entry";
    Menu "j" ModalDown Both "the next entry";

    Palette "<Esc>" ModalCancel Both "close";
    Palette "<Enter>" ModalConfirm Both "run the highlighted entry";
    Palette "<Up>" ModalUp Both "the previous entry";
    Palette "<Down>" ModalDown Both "the next entry";
    Palette "<BS>" InputBackspace Both "delete a character of the filter";

    // The changes view.
    Changes "<Esc>" ModalCancel Both "close";
    Changes "q" ModalCancel Vim "close";
    Changes "<Up>" ModalUp Both "the previous file";
    Changes "<Down>" ModalDown Both "the next file";
    Changes "k" ModalUp Vim "the previous file";
    Changes "j" ModalDown Vim "the next file";
    Changes "n" ChangesNextHunk Both "the next hunk";
    Changes "p" ChangesPrevHunk Both "the previous hunk";
    Changes "<PgDn>" PagerPageDown Both "scroll the diff down";
    Changes "<PgUp>" PagerPageUp Both "scroll the diff up";
    Changes "c" ChangesComment Both "write a message about the hunk's lines";
    Changes "r" ChangesMarkReviewed Both "mark the file reviewed";
    Changes "e" ChangesOpenInEditor Both "open the file in your editor at the hunk";

    // The work view.
    Work "<Esc>" ModalCancel Both "close";
    Work "q" ModalCancel Vim "close";
    Work "<Up>" ModalUp Both "the row above";
    Work "<Down>" ModalDown Both "the row below";
    Work "k" ModalUp Vim "the row above";
    Work "j" ModalDown Vim "the row below";
    Work "s" WorkSteer Both "steer the selected work";
    Work "x" WorkCancel Both "stop the selected work";
    Work "g" WorkGoal Both "change the goal";
    Work "p" WorkPlay Both "play the loop, or pause it";
    Work "t" WorkRetry Both "try the selected step again";
    Work "d" WorkDone Both "mark the selected step done";
    Work "n" WorkSkip Both "skip the selected step";
    Work "R" WorkRerun Both "run the selected step again";
    Work "f" WorkKeep Both "leave a stale step as it is";
    Work "S" WorkStopStep Both "stop here: block the running step";
    Work "c" WorkCopyYaml Both "copy the loop as YAML";
    Work "a" WorkSave Both "save the loop";
    Work "A" WorkSaveTemplate Both "save the loop as a template";
    Work "C" WorkClose Both "remove the loop from the conversation";
    Work "e" WorkEdit Both "change the selected step: tell sven";
    Work "m" WorkMakeGeneric Both "ask sven to make the loop generic, to save it as a template";
    Work "<Enter>" WorkOpenAgent Both "show the selected agent's session";

    // The attention view.
    Attention "<Esc>" ModalCancel Both "close";
    Attention "q" ModalCancel Vim "close";
    Attention "<Up>" ModalUp Both "the item above";
    Attention "<Down>" ModalDown Both "the item below";
    Attention "k" ModalUp Vim "the item above";
    Attention "j" ModalDown Vim "the item below";
    Attention "<Enter>" AttentionGoTo Both "go to its conversation, where it is decided";
};
