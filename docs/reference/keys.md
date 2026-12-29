<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Generated from crates/tui/src/keymap/table.rs by `make generate/docs/keys`; edit the table, not this page.
-->

# Keys

Every key of the terminal interface, from its one key map. A profile
chooses the bindings: `vim` (the default: normal mode in the panes, insert
mode in the input box) or `cua` (the common desktop keys), set with
`tui.keys.profile`. `tui.keys.bind` overrides single bindings by scope and
key sequence, with an action's name or `none`:

```yaml
tui:
  keys:
    profile: vim
    bind:
      chat:
        "x": none
        "C-e": open_chat_item
```

sven refuses a configuration whose bindings conflict, and names both. A
sequence is chords separated by spaces (`C-w k`, `g g`); a chord is `C-`,
`A-` and `S-` modifiers and a character or a key in angle brackets
(`<Enter>`, `<F1>`). Keys a terminal takes for itself (`C-m`, `C-i`, `C-h`,
`C-[`, `C-z`, `C-s`, `C-q`) are never bound.

## global

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `C-w k` | ✓ | ✓ | `nav_up` | focus the pane above |
| `C-w <Up>` | ✓ | ✓ | `nav_up` | focus the pane above |
| `C-w j` | ✓ | ✓ | `nav_down` | focus the pane below |
| `C-w <Down>` | ✓ | ✓ | `nav_down` | focus the pane below |
| `C-w h` | ✓ | ✓ | `nav_left` | focus the pane to the left |
| `C-w <Left>` | ✓ | ✓ | `nav_left` | focus the pane to the left |
| `C-w l` | ✓ | ✓ | `nav_right` | focus the pane to the right |
| `C-w <Right>` | ✓ | ✓ | `nav_right` | focus the pane to the right |
| `C-w w` | ✓ | ✓ | `focus_next_pane` | focus the next pane |
| `C-w W` | ✓ | ✓ | `focus_prev_pane` | focus the previous pane |
| `C-w p` | ✓ | ✓ | `focus_last_pane` | focus the pane that had focus before |
| `C-w s` | ✓ | ✓ | `split_stacked` | split the pane: a second view of it below |
| `C-w v` | ✓ | ✓ | `split_beside` | split the pane: a second view of it beside |
| `C-w c` | ✓ | ✓ | `close_pane` | close the pane |
| `C-w q` | ✓ | ✓ | `close_pane` | close the pane |
| `C-w o` | ✓ | ✓ | `only_pane` | close every other pane |
| `C-w z` | ✓ | ✓ | `zoom_pane` | the pane alone, or back |
| `C-w =` | ✓ | ✓ | `equalise_panes` | give every pane the same room |
| `C-w +` | ✓ | ✓ | `pane_taller` | a taller pane; in the input box, a taller input box |
| `C-w -` | ✓ | ✓ | `pane_shorter` | a shorter pane; in the input box, a shorter input box |
| `C-w >` | ✓ | ✓ | `pane_wider` | a wider pane |
| `C-w <` | ✓ | ✓ | `pane_narrower` | a narrower pane |
| `C-w e` | ✓ | ✓ | `resize_mode` | resize the pane with h j k l or the arrows until Esc |
| `C-w x` | ✓ | ✓ | `swap_pane` | exchange the pane with the next one |
| `C-w r` | ✓ | ✓ | `rotate_panes` | move the panes one place on |
| `C-w R` | ✓ | ✓ | `rotate_panes_back` | move the panes one place back |
| `C-w H` | ✓ | ✓ | `move_pane_far_left` | move the pane to the far left |
| `C-w J` | ✓ | ✓ | `move_pane_far_bottom` | move the pane to the bottom |
| `C-w K` | ✓ | ✓ | `move_pane_far_top` | move the pane to the top |
| `C-w L` | ✓ | ✓ | `move_pane_far_right` | move the pane to the far right |
| `C-w t` | ✓ | ✓ | `new_tab` | a new tab with a second view like the one in focus |
| `C-w T` | ✓ | ✓ | `move_pane_to_new_tab` | move the pane to a new tab of its own |
| `C-w g t` | ✓ | ✓ | `next_tab` | show the next tab |
| `C-w g T` | ✓ | ✓ | `previous_tab` | show the previous tab |
| `C-w <Space>` | ✓ | ✓ | `next_layout` | arrange the tab as the next layout |
| `C-w S` | ✓ | ✓ | `save_layout` | show the tab's arrangement, to save as a layout |
| `C-w f` | ✓ | ✓ | `pin_pane` | pin the pane: it keeps what it shows; or unpin it |
| `C-w 1` | ✓ | ✓ | `go_to_tab_1` | show tab 1 |
| `C-w 2` | ✓ | ✓ | `go_to_tab_2` | show tab 2 |
| `C-w 3` | ✓ | ✓ | `go_to_tab_3` | show tab 3 |
| `C-w 4` | ✓ | ✓ | `go_to_tab_4` | show tab 4 |
| `C-w 5` | ✓ | ✓ | `go_to_tab_5` | show tab 5 |
| `C-w 6` | ✓ | ✓ | `go_to_tab_6` | show tab 6 |
| `C-w 7` | ✓ | ✓ | `go_to_tab_7` | show tab 7 |
| `C-w 8` | ✓ | ✓ | `go_to_tab_8` | show tab 8 |
| `C-w 9` | ✓ | ✓ | `go_to_tab_9` | show tab 9 |
| `C-w a` | ✓ | ✓ | `open_work` | the work view: the agents among the runs (where the agents panel was) |
| `S-<F10>` | ✓ | ✓ | `open_menu` | the menu of what the cursor is on |
| `<F1>` | ✓ | ✓ | `help` | show every key |
| `<F4>` | ✓ | ✓ | `cycle_mode` | switch the agent mode |
| `C-t` | ✓ | ✓ | `open_pager` | open the conversation in the viewer |
| `C-r` | ✓ | ✓ | `open_library` | open the session library |
| `C-p` | ✓ | ✓ | `open_palette` | the command palette: every action, command and view |
| `<F6>` | ✓ | ✓ | `open_changes` | the changes view: the files the conversation changed |
| `<F7>` | ✓ | ✓ | `open_work` | the work view: runs, steps, attempts, gates and agents |
| `<F9>` | ✓ | ✓ | `open_attention` | the attention view: what waits for you in every conversation |
| `<F12>` | ✓ | ✓ | `open_record` | the activity view: the journal entries and live frames, with their ids |

## input

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `C-o` | ✓ | ✓ | `attach` | attach a file, or what you have on the service |
| `<PgUp>` | ✓ | ✓ | `scroll_full_page_up` | scroll the conversation a page up |
| `<PgDn>` | ✓ | ✓ | `scroll_full_page_down` | scroll the conversation a page down |
| `<Enter>` | ✓ | ✓ | `submit` | send the message |
| `A-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline |
| `S-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline (a terminal with the Kitty keyboard protocol) |
| `C-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline (a terminal with the Kitty keyboard protocol) |
| `C-j` | ✓ | ✓ | `input_newline` | insert a newline |
| `<Esc>` | ✓ |  | `leave_insert` | leave the input box for the conversation, keeping the text |
| `<Esc>` |  | ✓ | `input_escape` | cancel the edit, or clear the input box |
| `C-c` | ✓ | ✓ | `interrupt_agent` | stop the agent |
| `C-x` | ✓ | ✓ | `cancel_running_tool` | stop the tool call started last; the turn goes on |
| `C-u` | ✓ | ✓ | `input_delete_to_start` | delete to the start of the line |
| `C-k` | ✓ | ✓ | `input_delete_to_end` | delete to the end of the line |
| `C-g` | ✓ | ✓ | `toggle_voice` | start or stop dictation |
| `C-<Up>` | ✓ | ✓ | `input_history_up` | an older message you sent |
| `C-<Down>` | ✓ | ✓ | `input_history_down` | a newer message you sent |
| `<Tab>` | ✓ | ✓ | `completion_next` | complete |
| `<BackTab>` | ✓ | ✓ | `completion_prev` | complete, backwards |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete the character before the cursor |
| `<Del>` | ✓ | ✓ | `input_delete` | delete the character under the cursor |
| `C-<Left>` | ✓ | ✓ | `input_move_word_left` | a word left |
| `C-<Right>` | ✓ | ✓ | `input_move_word_right` | a word right |
| `<Left>` | ✓ | ✓ | `input_move_cursor_left` | a character left |
| `<Right>` | ✓ | ✓ | `input_move_cursor_right` | a character right |
| `<Up>` | ✓ | ✓ | `input_move_line_up` | a line up; on the first line, an older message |
| `<Down>` | ✓ | ✓ | `input_move_line_down` | a line down; on the last line, a newer message |
| `A-<PgUp>` | ✓ | ✓ | `input_page_up` | a page up in the input box |
| `A-<PgDn>` | ✓ | ✓ | `input_page_down` | a page down in the input box |
| `<Home>` | ✓ | ✓ | `input_move_line_start` | the start of the line |
| `<End>` | ✓ | ✓ | `input_move_line_end` | the end of the line |

## completion

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Enter>` | ✓ | ✓ | `completion_select` | take the highlighted completion |
| `<Esc>` | ✓ | ✓ | `completion_cancel` | close the menu |
| `<Down>` | ✓ | ✓ | `completion_next` | the next completion |
| `<Tab>` | ✓ | ✓ | `completion_next` | the next completion |
| `<Up>` | ✓ | ✓ | `completion_prev` | the previous completion |
| `<BackTab>` | ✓ | ✓ | `completion_prev` | the previous completion |

## chat

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Space> f` | ✓ |  | `attach` | attach a file, or what you have on the service |
| `<PgUp>` | ✓ | ✓ | `scroll_full_page_up` | scroll the conversation a page up |
| `<PgDn>` | ✓ | ✓ | `scroll_full_page_down` | scroll the conversation a page down |
| `<Space> p` | ✓ |  | `open_palette` | the command palette |
| `<Space> c` | ✓ |  | `open_changes` | the changes view |
| `<Space> w` | ✓ |  | `open_work` | the work view |
| `<Space> a` | ✓ |  | `open_attention` | the attention view |
| `<Space> j` | ✓ |  | `open_record` | the activity view |
| `<Space> r` | ✓ |  | `open_library` | the session library |
| `i` | ✓ |  | `focus_input` | write in the input box |
| `a` | ✓ |  | `focus_input` | write in the input box |
| `<Esc>` |  | ✓ | `focus_input` | write in the input box |
| `C-c` | ✓ | ✓ | `interrupt_agent` | stop the agent |
| `k` | ✓ |  | `chat_highlight_up` | the previous entry |
| `j` | ✓ |  | `chat_highlight_down` | the next entry |
| `<Up>` | ✓ | ✓ | `chat_highlight_up` | the previous entry |
| `<Down>` | ✓ | ✓ | `chat_highlight_down` | the next entry |
| `<Enter>` | ✓ | ✓ | `activate_chat_item` | edit a message; expand anything else |
| `l` | ✓ |  | `expand_chat_item` | expand; into an expanded run or a result's box |
| `h` | ✓ |  | `collapse_chat_item` | collapse; out of a run |
| `<Right>` | ✓ | ✓ | `expand_chat_item` | expand; into an expanded run or a result's box |
| `v` | ✓ |  | `select_chars` | select text from the highlighted entry |
| `V` | ✓ |  | `select_lines` | select whole lines from the highlighted entry |
| `A-v` |  | ✓ | `select_chars` | select text from the highlighted entry |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the highlighted entry |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `<Left>` | ✓ | ✓ | `collapse_chat_item` | collapse; out of a run |
| `<Tab>` | ✓ |  | `toggle_chat_item` | expand or collapse the entry |
| `<Space>` |  | ✓ | `toggle_chat_item` | expand or collapse the entry |
| `o` | ✓ |  | `open_chat_item` | open the entry in full in the viewer |
| `C-o` |  | ✓ | `open_chat_item` | open the entry in full in the viewer |
| `K` | ✓ |  | `scroll_up` | scroll a line up |
| `J` | ✓ |  | `scroll_down` | scroll a line down |
| `C-u` | ✓ |  | `scroll_page_up` | scroll half a page up |
| `C-d` | ✓ |  | `scroll_page_down` | scroll half a page down |
| `C-<Up>` |  | ✓ | `scroll_up` | scroll a line up |
| `C-<Down>` |  | ✓ | `scroll_down` | scroll a line down |
| `S-<Up>` |  | ✓ | `scroll_page_up` | scroll half a page up |
| `S-<Down>` |  | ✓ | `scroll_page_down` | scroll half a page down |
| `g g` | ✓ |  | `scroll_top` | the very top |
| `m` | ✓ |  | `open_menu` | the menu of the highlighted entry |
| `g t` | ✓ |  | `next_tab` | show the next tab |
| `g T` | ✓ |  | `previous_tab` | show the previous tab |
| `G` | ✓ |  | `scroll_bottom` | the very bottom; follow the output |
| `<Home>` |  | ✓ | `scroll_top` | the very top |
| `<End>` |  | ✓ | `scroll_bottom` | the very bottom; follow the output |
| `/` | ✓ |  | `search_open` | search |
| `C-f` |  | ✓ | `search_open` | search |
| `n` | ✓ |  | `search_next_match` | the next match |
| `N` | ✓ |  | `search_prev_match` | the previous match |
| `<F3>` |  | ✓ | `search_next_match` | the next match |
| `S-<F3>` |  | ✓ | `search_prev_match` | the previous match |
| `?` | ✓ |  | `show_chat_help` | the conversation's keys |
| `S-<F1>` |  | ✓ | `show_chat_help` | the conversation's keys |
| `e` | ✓ |  | `edit_message_at_cursor` | edit the message |
| `<F2>` | ✓ | ✓ | `edit_message_at_cursor` | edit the message |
| `d` | ✓ |  | `delete_chat_segment` | remove the conversation from this entry on |
| `<F8>` | ✓ | ✓ | `delete_chat_segment` | remove the conversation from this entry on |
| `x` | ✓ |  | `remove_chat_segment` | remove only this entry |
| `<Del>` |  | ✓ | `remove_chat_segment` | remove only this entry |
| `r` | ✓ |  | `rerun_from_segment` | send the conversation again up to this entry |
| `<F5>` |  | ✓ | `rerun_from_segment` | send the conversation again up to this entry |
| `y` | ✓ |  | `copy_segment` | copy the entry |
| `Y` | ✓ |  | `copy_all` | copy the whole conversation |
| `A-y` |  | ✓ | `copy_segment` | copy the entry |
| `A-Y` |  | ✓ | `copy_all` | copy the whole conversation |
| `q` | ✓ |  | `focus_queue` | the queued messages |
| `A-q` |  | ✓ | `focus_queue` | the queued messages |
| `C-<Enter>` | ✓ | ✓ | `submit_buffer_to_agent` | send the editor buffer to the agent |

## queue

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<PgUp>` | ✓ | ✓ | `scroll_full_page_up` | scroll the conversation a page up |
| `<PgDn>` | ✓ | ✓ | `scroll_full_page_down` | scroll the conversation a page down |
| `k` | ✓ |  | `queue_nav_up` | the previous message |
| `j` | ✓ |  | `queue_nav_down` | the next message |
| `<Up>` | ✓ | ✓ | `queue_nav_up` | the previous message |
| `<Down>` | ✓ | ✓ | `queue_nav_down` | the next message |
| `e` | ✓ | ✓ | `queue_edit_selected` | edit it |
| `<Enter>` | ✓ | ✓ | `force_submit_queued_message` | send it now; the running turn takes it |
| `f` | ✓ | ✓ | `force_submit_queued_message` | send it now; the running turn takes it |
| `s` | ✓ | ✓ | `queue_submit_selected` | send it when the agent is idle |
| `d` | ✓ |  | `delete_queued_message` | delete it |
| `<Del>` | ✓ | ✓ | `delete_queued_message` | delete it |
| `<Esc>` | ✓ | ✓ | `focus_input` | back to the input box |
| `q` | ✓ |  | `focus_input` | back to the input box |

## search

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<PgUp>` | ✓ | ✓ | `scroll_full_page_up` | scroll the conversation a page up |
| `<PgDn>` | ✓ | ✓ | `scroll_full_page_down` | scroll the conversation a page down |
| `<Esc>` | ✓ | ✓ | `search_close` | close, staying on the match |
| `<Enter>` | ✓ | ✓ | `search_close` | close, staying on the match |
| `<BS>` | ✓ | ✓ | `search_backspace` | delete a character |
| `<Down>` | ✓ | ✓ | `search_next_match` | the next match |
| `<Up>` | ✓ | ✓ | `search_prev_match` | the previous match |

## edit

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Enter>` | ✓ | ✓ | `edit_message_confirm` | keep the edit |
| `<Esc>` | ✓ | ✓ | `edit_message_cancel` | drop the edit |
| `A-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline |
| `S-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline (a terminal with the Kitty keyboard protocol) |
| `C-<Enter>` | ✓ | ✓ | `input_newline` | insert a newline (a terminal with the Kitty keyboard protocol) |
| `C-j` | ✓ | ✓ | `input_newline` | insert a newline |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete the character before the cursor |
| `<Del>` | ✓ | ✓ | `input_delete` | delete the character under the cursor |
| `C-<Left>` | ✓ | ✓ | `input_move_word_left` | a word left |
| `C-<Right>` | ✓ | ✓ | `input_move_word_right` | a word right |
| `<Left>` | ✓ | ✓ | `input_move_cursor_left` | a character left |
| `<Right>` | ✓ | ✓ | `input_move_cursor_right` | a character right |
| `<Up>` | ✓ | ✓ | `input_move_line_up` | a line up |
| `<Down>` | ✓ | ✓ | `input_move_line_down` | a line down |
| `<PgUp>` | ✓ | ✓ | `input_page_up` | a page up |
| `<PgDn>` | ✓ | ✓ | `input_page_down` | a page down |
| `<Home>` | ✓ | ✓ | `input_move_line_start` | the start of the line |
| `<End>` | ✓ | ✓ | `input_move_line_end` | the end of the line |
| `C-u` | ✓ | ✓ | `input_delete_to_start` | delete to the start of the line |
| `C-k` | ✓ | ✓ | `input_delete_to_end` | delete to the end of the line |

## picker

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the cursor |
| `V` | ✓ |  | `select_lines` | select whole lines from the cursor |
| `A-v` |  | ✓ | `select_chars` | select text from the cursor |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the cursor |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `<Esc>` | ✓ | ✓ | `session_picker_close` | close |
| `A-q` |  | ✓ | `session_picker_close` | close |
| `q` | ✓ |  | `session_picker_close` | close |
| `j` | ✓ |  | `session_picker_next` | the next session |
| `k` | ✓ |  | `session_picker_prev` | the previous session |
| `<Down>` | ✓ | ✓ | `session_picker_next` | the next session |
| `<Up>` | ✓ | ✓ | `session_picker_prev` | the previous session |
| `<Enter>` | ✓ | ✓ | `session_picker_select` | open it in a chat pane beside |
| `e` | ✓ | ✓ | `library_show_here` | show it in the chat pane you came from |
| `/` | ✓ | ✓ | `library_search` | search titles, labels and directories |
| `f` | ✓ | ✓ | `library_filter` | the next state filter: chats, all chats, needs you, active, completed, archived |
| `h` | ✓ | ✓ | `library_here` | only this directory's conversations, or all |
| `<Space>` | ✓ | ✓ | `library_mark` | mark or unmark it, to act on many |
| `r` | ✓ | ✓ | `library_rename` | rename it |
| `l` | ✓ | ✓ | `library_label` | label it, or add labels to the marked ones |
| `y` | ✓ | ✓ | `library_fork` | fork it: a new conversation with its history |
| `d` | ✓ | ✓ | `library_delete` | delete it, or the marked ones |
| `a` | ✓ | ✓ | `library_archive` | archive it, or the marked ones; take an archived one out of the archive |

## pager

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the cursor |
| `V` | ✓ |  | `select_lines` | select whole lines from the cursor |
| `A-v` |  | ✓ | `select_chars` | select text from the cursor |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the cursor |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `q` | ✓ |  | `pager_close` | close |
| `<Esc>` | ✓ | ✓ | `pager_close` | close |
| `y` | ✓ |  | `pager_copy` | copy its link |
| `A-y` |  | ✓ | `pager_copy` | copy its link |
| `j` | ✓ |  | `pager_line_down` | a line down |
| `k` | ✓ |  | `pager_line_up` | a line up |
| `J` | ✓ |  | `pager_line_down` | a line down |
| `K` | ✓ |  | `pager_line_up` | a line up |
| `C-e` | ✓ |  | `pager_line_down` | a line down |
| `C-y` | ✓ |  | `pager_line_up` | a line up |
| `<Down>` | ✓ | ✓ | `pager_line_down` | a line down |
| `<Up>` | ✓ | ✓ | `pager_line_up` | a line up |
| `C-d` | ✓ |  | `pager_half_down` | half a page down |
| `C-u` | ✓ |  | `pager_half_up` | half a page up |
| `A-<Down>` |  | ✓ | `pager_half_down` | half a page down |
| `A-<Up>` |  | ✓ | `pager_half_up` | half a page up |
| `C-f` | ✓ |  | `pager_page_down` | a page down |
| `<Space>` | ✓ | ✓ | `pager_page_down` | a page down |
| `<PgDn>` | ✓ | ✓ | `pager_page_down` | a page down |
| `<PgUp>` | ✓ | ✓ | `pager_page_up` | a page up |
| `g g` | ✓ |  | `pager_top` | the top |
| `G` | ✓ |  | `pager_bottom` | the bottom |
| `<Home>` | ✓ | ✓ | `pager_top` | the top |
| `<End>` | ✓ | ✓ | `pager_bottom` | the bottom |
| `/` | ✓ |  | `pager_search` | search forward |
| `?` | ✓ |  | `pager_search_backward` | search backward |
| `n` | ✓ |  | `pager_next` | the next match |
| `N` | ✓ |  | `pager_prev` | the previous match |
| `C-f` |  | ✓ | `pager_search` | search forward |
| `S-<F3>` |  | ✓ | `pager_search_backward` | search backward |
| `<F3>` |  | ✓ | `pager_next` | the next match |
| `A-<F3>` |  | ✓ | `pager_prev` | the previous match |

## question

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close it unanswered |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | answer with the focused option |
| `<Up>` | ✓ | ✓ | `modal_up` | the previous option; before the first, the previous question |
| `<Down>` | ✓ | ✓ | `modal_down` | the next option |
| `k` | ✓ |  | `modal_up` | the previous option; before the first, the previous question |
| `j` | ✓ |  | `modal_down` | the next option |
| `<Space>` | ✓ | ✓ | `modal_select` | select the focused option |
| `o` | ✓ | ✓ | `modal_accept` | open the page the question asks to open |
| `1` | ✓ | ✓ | `choose_option_1` | choose option 1 |
| `2` | ✓ | ✓ | `choose_option_2` | choose option 2 |
| `3` | ✓ | ✓ | `choose_option_3` | choose option 3 |
| `4` | ✓ | ✓ | `choose_option_4` | choose option 4 |
| `5` | ✓ | ✓ | `choose_option_5` | choose option 5 |
| `6` | ✓ | ✓ | `choose_option_6` | choose option 6 |
| `7` | ✓ | ✓ | `choose_option_7` | choose option 7 |
| `8` | ✓ | ✓ | `choose_option_8` | choose option 8 |
| `9` | ✓ | ✓ | `choose_option_9` | choose option 9 |

## question_text

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | stop writing, keeping the options |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | end writing |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete the character before the cursor |
| `<Del>` | ✓ | ✓ | `input_delete` | delete the character under the cursor |
| `<Left>` | ✓ | ✓ | `input_move_cursor_left` | a character left |
| `<Right>` | ✓ | ✓ | `input_move_cursor_right` | a character right |
| `<Home>` | ✓ | ✓ | `input_move_line_start` | the start |
| `<End>` | ✓ | ✓ | `input_move_line_end` | the end |

## confirm

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close it |
| `<Left>` | ✓ | ✓ | `modal_toggle` | the other button |
| `<Right>` | ✓ | ✓ | `modal_toggle` | the other button |
| `<Tab>` | ✓ | ✓ | `modal_toggle` | the other button |
| `<BackTab>` | ✓ | ✓ | `modal_toggle` | the other button |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | press the focused button |
| `<Space>` | ✓ | ✓ | `modal_confirm` | press the focused button |

## palette

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | run the highlighted entry |
| `<Up>` | ✓ | ✓ | `modal_up` | the previous entry |
| `<Down>` | ✓ | ✓ | `modal_down` | the next entry |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete a character of the filter |

## changes

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the cursor |
| `V` | ✓ |  | `select_lines` | select whole lines from the cursor |
| `A-v` |  | ✓ | `select_chars` | select text from the cursor |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the cursor |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close |
| `q` | ✓ |  | `modal_cancel` | close |
| `<Up>` | ✓ | ✓ | `modal_up` | the previous file |
| `<Down>` | ✓ | ✓ | `modal_down` | the next file |
| `k` | ✓ |  | `modal_up` | the previous file |
| `j` | ✓ |  | `modal_down` | the next file |
| `n` | ✓ | ✓ | `changes_next_hunk` | the next hunk |
| `p` | ✓ | ✓ | `changes_prev_hunk` | the previous hunk |
| `<PgDn>` | ✓ | ✓ | `pager_page_down` | scroll the diff down |
| `<PgUp>` | ✓ | ✓ | `pager_page_up` | scroll the diff up |
| `c` | ✓ | ✓ | `changes_comment` | write a message about the hunk's lines |
| `r` | ✓ | ✓ | `changes_mark_reviewed` | mark the file reviewed |
| `e` | ✓ | ✓ | `changes_open_in_editor` | open the file in your editor at the hunk |

## work

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the cursor |
| `V` | ✓ |  | `select_lines` | select whole lines from the cursor |
| `A-v` |  | ✓ | `select_chars` | select text from the cursor |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the cursor |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close |
| `q` | ✓ |  | `modal_cancel` | close |
| `<Up>` | ✓ | ✓ | `modal_up` | the row above |
| `<Down>` | ✓ | ✓ | `modal_down` | the row below |
| `k` | ✓ |  | `modal_up` | the row above |
| `j` | ✓ |  | `modal_down` | the row below |
| `s` | ✓ | ✓ | `work_steer` | steer the selected work |
| `x` | ✓ | ✓ | `work_cancel` | stop the selected work |
| `g` | ✓ | ✓ | `work_goal` | change the goal |
| `p` | ✓ | ✓ | `work_play` | play the loop, or pause it |
| `t` | ✓ | ✓ | `work_retry` | try the selected step again |
| `d` | ✓ | ✓ | `work_done` | mark the selected step done |
| `n` | ✓ | ✓ | `work_skip` | skip the selected step |
| `R` | ✓ | ✓ | `work_rerun` | run the selected step again |
| `f` | ✓ | ✓ | `work_keep` | leave a stale step as it is |
| `S` | ✓ | ✓ | `work_stop_step` | stop here: block the running step |
| `c` | ✓ | ✓ | `work_copy_yaml` | copy the loop as YAML |
| `a` | ✓ | ✓ | `work_save` | save the loop |
| `A` | ✓ | ✓ | `work_save_template` | save the loop as a template |
| `C` | ✓ | ✓ | `work_close` | remove the loop from the conversation |
| `e` | ✓ | ✓ | `work_edit` | change the selected step: tell sven |
| `m` | ✓ | ✓ | `work_make_generic` | ask sven to make the loop generic, to save it as a template |
| `<Enter>` | ✓ | ✓ | `work_open_agent` | show the selected agent's session |

## attention

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the cursor |
| `V` | ✓ |  | `select_lines` | select whole lines from the cursor |
| `A-v` |  | ✓ | `select_chars` | select text from the cursor |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the cursor |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close |
| `q` | ✓ |  | `modal_cancel` | close |
| `<Up>` | ✓ | ✓ | `modal_up` | the item above |
| `<Down>` | ✓ | ✓ | `modal_down` | the item below |
| `k` | ✓ |  | `modal_up` | the item above |
| `j` | ✓ |  | `modal_down` | the item below |
| `<Enter>` | ✓ | ✓ | `attention_go_to` | go to its conversation, where it is decided |

## picker_text

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | cancel |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | apply |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete a character |

## resize

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `h` | ✓ | ✓ | `pane_narrower` | move the border left |
| `<Left>` | ✓ | ✓ | `pane_narrower` | move the border left |
| `l` | ✓ | ✓ | `pane_wider` | move the border right |
| `<Right>` | ✓ | ✓ | `pane_wider` | move the border right |
| `k` | ✓ | ✓ | `pane_shorter` | move the border up |
| `<Up>` | ✓ | ✓ | `pane_shorter` | move the border up |
| `j` | ✓ | ✓ | `pane_taller` | move the border down |
| `<Down>` | ✓ | ✓ | `pane_taller` | move the border down |
| `<Esc>` | ✓ | ✓ | `resize_mode_end` | end the resize mode |
| `<Enter>` | ✓ | ✓ | `resize_mode_end` | end the resize mode |
| `q` | ✓ | ✓ | `resize_mode_end` | end the resize mode |

## menu

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close the menu |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | choose the highlighted entry |
| `<Up>` | ✓ | ✓ | `modal_up` | the previous entry |
| `<Down>` | ✓ | ✓ | `modal_down` | the next entry |
| `k` | ✓ | ✓ | `modal_up` | the previous entry |
| `j` | ✓ | ✓ | `modal_down` | the next entry |

## result

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `v` | ✓ |  | `select_chars` | select text from the box's first shown line |
| `V` | ✓ |  | `select_lines` | select whole lines from the box's first shown line |
| `A-v` |  | ✓ | `select_chars` | select text from the box's first shown line |
| `A-V` |  | ✓ | `select_lines` | select whole lines from the box's first shown line |
| `S-<Left>` |  | ✓ | `select_left` | select a character to the left |
| `S-<Right>` |  | ✓ | `select_right` | select a character to the right |
| `S-<Up>` |  | ✓ | `select_up` | select to the line above |
| `S-<Down>` |  | ✓ | `select_down` | select to the line below |
| `j` | ✓ |  | `result_down` | scroll the result a line down |
| `<Down>` | ✓ | ✓ | `result_down` | scroll the result a line down |
| `k` | ✓ |  | `result_up` | scroll the result a line up |
| `<Up>` | ✓ | ✓ | `result_up` | scroll the result a line up |
| `C-d` | ✓ |  | `result_half_down` | scroll the result half a box down |
| `<PgDn>` | ✓ | ✓ | `result_half_down` | scroll the result half a box down |
| `C-u` | ✓ |  | `result_half_up` | scroll the result half a box up |
| `<PgUp>` | ✓ | ✓ | `result_half_up` | scroll the result half a box up |
| `g g` | ✓ |  | `result_top` | the result's first line |
| `<Home>` | ✓ | ✓ | `result_top` | the result's first line |
| `G` | ✓ |  | `result_bottom` | the result's last line |
| `<End>` | ✓ | ✓ | `result_bottom` | the result's last line |
| `h` | ✓ |  | `result_leave` | leave the box |
| `<Left>` | ✓ | ✓ | `result_leave` | leave the box |
| `<Esc>` | ✓ | ✓ | `result_leave` | leave the box |
| `<Enter>` | ✓ | ✓ | `open_chat_item` | open the whole result in the viewer |
| `o` | ✓ |  | `open_chat_item` | open the whole result in the viewer |
| `y` | ✓ |  | `result_copy` | copy the whole result |
| `A-y` |  | ✓ | `result_copy` | copy the whole result |

## select

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `h` | ✓ |  | `select_left` | move the end of the selection left |
| `l` | ✓ |  | `select_right` | move the end of the selection right |
| `k` | ✓ |  | `select_up` | move the end of the selection up |
| `j` | ✓ |  | `select_down` | move the end of the selection down |
| `w` | ✓ |  | `select_word_next` | the end to the next word |
| `b` | ✓ |  | `select_word_back` | the end to the word before |
| `0` | ✓ |  | `select_line_start` | the end to the start of its line |
| `$` | ✓ |  | `select_line_end` | the end to the end of its line |
| `g g` | ✓ |  | `select_top` | the end to the first line |
| `G` | ✓ |  | `select_bottom` | the end to the last line |
| `C-d` | ✓ |  | `select_half_down` | the end half a page down |
| `C-u` | ✓ |  | `select_half_up` | the end half a page up |
| `y` | ✓ |  | `select_copy` | copy the selection and end it |
| `S-<Left>` |  | ✓ | `select_left` | move the end of the selection left |
| `S-<Right>` |  | ✓ | `select_right` | move the end of the selection right |
| `S-<Up>` |  | ✓ | `select_up` | move the end of the selection up |
| `S-<Down>` |  | ✓ | `select_down` | move the end of the selection down |
| `C-S-<Right>` |  | ✓ | `select_word_next` | the end to the next word |
| `C-S-<Left>` |  | ✓ | `select_word_back` | the end to the word before |
| `S-<Home>` |  | ✓ | `select_line_start` | the end to the start of its line |
| `S-<End>` |  | ✓ | `select_line_end` | the end to the end of its line |
| `C-S-<Home>` |  | ✓ | `select_top` | the end to the first line |
| `C-S-<End>` |  | ✓ | `select_bottom` | the end to the last line |
| `S-<PgDn>` |  | ✓ | `select_half_down` | the end half a page down |
| `S-<PgUp>` |  | ✓ | `select_half_up` | the end half a page up |
| `C-C` |  | ✓ | `select_copy` | copy the selection and end it |

## files

| Keys | vim | cua | Action | Does |
|---|---|---|---|---|
| `<Esc>` | ✓ | ✓ | `modal_cancel` | close the dialog |
| `<Enter>` | ✓ | ✓ | `modal_confirm` | open the folder, or choose the file |
| `<Up>` | ✓ | ✓ | `modal_up` | the previous entry |
| `<Down>` | ✓ | ✓ | `modal_down` | the next entry |
| `<BS>` | ✓ | ✓ | `input_backspace` | delete a character; on an empty line, the folder above |
| `<Tab>` | ✓ | ✓ | `files_complete` | complete the name |
| `A-.` | ✓ | ✓ | `files_hidden` | show or hide hidden entries |
