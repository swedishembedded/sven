# Interactive use

The terminal interface, sessions, slash commands and the keys that drive them.

## The TUI in depth

### Start-up

The terminal draws and takes keys at once. The model, the tool (MCP) servers and
the project's context load in the background, and the status bar says
"Starting: model and tool servers" until they are ready. You can type, and send
a message, at once: the message is shown as sent and waits, so it is processed
after the loading ends and not before. When the tools are listed in full, the
first model request has the tools of every server that answered within 20
seconds; with deferred disclosure the first request starts at once, and the
discovery tool waits for the servers. A server that did not answer in 20 seconds
is named in a toast, and its tools join when it answers. The slash menu shows
the commands of the servers' prompts as soon as the servers offer them, and
again when they change.

### Layout

The TUI has a status bar and, below it, one or more panes. A pane holds a view:
the chat (the conversation, its queue panel and its input box), the
work view, the changes view, the attention view, the library, the viewer. The
first time, the chat is the only pane and spans the whole terminal; after that
sven starts as you left it in the project. A view's key (`F6`, `F7`,
`F9`, `Ctrl+R`, `Ctrl+T`) opens it in a new pane beside the pane in focus: side by
side when that pane is wide, stacked when it is tall. The same key again puts focus
on the view, or closes it when it has focus. Each pane has one title row with the
view's name and state (`work · 1 needs you`); the pane in focus has a heavy rule.

![the chat beside the changes view over the work view, the work pane in focus](../images/sven-review.webp)

```
┌─────────────────────────────────────────────────────────────┐
│ ⬡ sven │ ⠿ gpt-4o │ agent │ ctx ██░░░ 18%  in: 32k out: 1k  │  status bar
├─────────────────────────────────────────────────────────────┤
│                                                              │
│   chat pane                                                  │
│   (scrollable conversation history)                          │
│                                                              │
├─────────────────────────────────────────────────────────────┤
│ > type here and press Enter                                  │  input box
└─────────────────────────────────────────────────────────────┘
```

**Status bar** - always visible at the top. From left to right:
- A spinner while the agent is working
- The model name
- The current agent mode (`research`, `plan` or `agent`)
- Context usage as a bar and a percentage
- Cumulative input and output token counts, the cache-hit rate and the cost in
  USD once the provider has reported them
- The name of any tool currently running, or, when it says more, what the
  conversation is doing: what waits for you (`Waiting for your review:
  approve-plan`), the step a loop runs (`Running build, attempt 2`), where a
  paused loop stopped, or that the connection is lost. Plain chat shows none
  of it.
- On the right, the keys of the focused pane, from your key map

**Attention bar** - one line above the input box while something waits for
you: a question, an approval, a loop's review, or an interrupted operation
whose outcome you must confirm. It names the first and counts the rest.

**Chat pane** - the conversation history: your messages, the agent's answers
and the tools it ran. Tools the agent ran one after another, with no text of
its own in between, are folded into one row, `▸ Ran 4 tools · 1 failed ·
3.2s`; a single tool shows as its own row (icon, what it worked on, `✓` or
`✗`, and how long it took). Expand the run to see a row per tool, and expand
a tool to see what it was asked to do - the command, the path, an edit's
diff - and its output. Nothing expands to more than one chat pane's height:
a longer view ends in `… N more lines · o: open in viewer`, and `o` shows all
of it full screen. See [tools in the chat](#tools-in-the-chat). The pane
scrolls independently of the input box. The model's thinking is not drawn
unless `tui.show_thinking` is set; while it streams, the status bar says
`Thinking`.

**Input box** - a multi-line text field. `Enter` sends the message, `Alt+Enter`
inserts a newline (`Shift+Enter` and `Ctrl+J` also work). `Ctrl+Up` / `Ctrl+Down`
walk through the history of messages you sent. Paste a whole plan into it, up
to 100 KB of text, and the agent acts on it as written. A longer paste is
attached instead: it is kept as a file in sven's data directory
(`sven/pastes/`), the box shows it as an attachment, and the message asks the
agent to read it in full. The pasted path of an image is attached the same way.

**Subagents** - the chat's title says how many run (`Chat · 2 agents`); the work
view lists them and opens each one's session. See [subagents](#subagents).

**Queue panel** - messages sent while the agent is working are queued and sent
together, as one message, when the turn ends. See [the queue panel](#the-queue-panel).

Press `F1` for an overlay that lists the keys of the pane in focus. Every key
comes from one key map, listed in the [key reference](../reference/keys.md):
the default profile, `vim`, gives the panes vim's normal mode (`i` or `a`
writes in the input box, `Esc` leaves it with its text kept), and the `cua`
profile gives the common desktop keys instead (`tui.keys.profile`).

Press `Ctrl+P` (or `Space p` in the chat pane) for the command palette: it
lists the actions of the pane in focus and the global ones with their keys,
every slash command, and what you can do to the conversation now, with the
reason when you cannot. Type to filter, `Enter` runs the entry or puts its
command in the input box, `Esc` closes it.

Press `F6` (or `Space c` in the chat pane) for the changes view: the files the
conversation changed, each with the lines added and removed against the last
commit, and the selected file's diff by hunk. `n` and `p` move between hunks,
`c` writes a message about the hunk's lines in the input box (sent while the
agent works, it steers the answer), `r` marks the file reviewed, which the
conversation's journal records, and `e` opens the file at the hunk in
`$VISUAL` or `$EDITOR`. The view never commits, pushes or merges.

Press `F7` (or `Space w` in the chat pane) for the work view: the
conversation's loop runs with their steps, the items of repeated steps, the
attempts and the gates and tasks that wait for you, then the session's agents,
each with its state and, for a run, how many steps are done. The pane on the
right shows the selected row's details and every action for it: with its key
(`s` steer, `x` stop, `g` change the goal) when the terminal can carry it out,
or the reason it cannot (a loop's pause, resume and retry need a connected
host).

Press `F9` (or `Space a` in the chat pane) for the attention view: what waits
for you in every open conversation (questions, approvals, a loop's gates and
interrupted tasks), each conversation with its items under it. The right pane
shows what the selected item asks and the decisions it takes; `Enter` goes to
its conversation, where you decide it.

Press `F12` (or `Space j` in the chat pane) for the activity view: the active
conversation's journal entries, each with its id, kind, answer and writer,
then the latest 200 live frames this terminal received, in the viewer, where
you can search and copy them.

---

With `NO_COLOR` set to anything but empty (no-color.org), the terminal draws
without colours: text and emphasis only. Every state is also written as a
word, so nothing is lost.

---

### Focus and pane switching

One pane has focus; a click on a pane gives it focus, and the wheel scrolls the
pane under the pointer. Drag the column between panes side by side, or the
title row of a pane under another, to move that border; a click on a title row
shows that pane alone, and a second click brings the others back. Inside the chat, the transcript, the queue panel (while it
is shown) and the input box each take focus; focus starts on
the input box. The `Ctrl+W` chord moves between them and between panes, as in vim:

| Sequence | Effect |
|----------|--------|
| `Ctrl+W` then `h` `j` `k` `l` or an arrow | Focus the pane to the left, below, above, to the right (inside the chat, up and down first move between its parts) |
| `Ctrl+W` then `w` / `W` / `p` | The next pane, the previous one, the one that had focus before |
| `Ctrl+W` then `s` / `v` | Split the pane: a second view of it below / beside |
| `Ctrl+W` then `c` or `q` / `o` | Close the pane / close every other pane |
| `Ctrl+W` then `z` | The pane alone, and back |
| `Ctrl+W` then `+` `-` `>` `<` | A taller, shorter, wider, narrower pane (in the input box, `+` and `-` resize the input box) |
| `Ctrl+W` then `e` | The resize mode: `h` `j` `k` `l` or the arrows move a border until `Esc` |
| `Ctrl+W` then `=` | Give every pane the same room |
| `Ctrl+W` then `x` / `r` / `R` | Exchange with the next pane / move the panes on / back |
| `Ctrl+W` then `H` `J` `K` `L` | Move the pane to the far left, bottom, top, right |
| `Ctrl+W` then `a` | Open the work view, where the agents are |
| `Ctrl+W` then `t` / `T` | A new tab with a second view like the one in focus / move the pane to a tab of its own |
| `Ctrl+W` then `1` to `9` | Show that tab |
| `Ctrl+W` then `g t` / `g T` | Show the next / the previous tab (`g t` and `g T` alone in the chat's transcript) |
| `Ctrl+W` then `f` | Pin the pane: it keeps what it shows; again to unpin |
| `Ctrl+W` then `Space` / `S` | Arrange the tab as the next layout / show the tab's arrangement, to save as a layout |

When the input box has focus, printable characters go to the text field. Closing
a chat pane stops nothing: the conversation goes on and is in the library. Every
key here can be changed in `tui.keys` (`docs/reference/keys.md`).

A right click, `Shift+F10`, or `m` on the chat's highlighted entry opens its
menu. On an answer of the model it copies the response as the model wrote it,
the response as plain text, the turn with its tool calls, or the turn as ATIF,
or opens the turn in the viewer; on a tool call it copies the arguments or the
result; on your own message it copies it or edits it to send again. The
changes view's menu copies the file's path or its diff and opens the file in
your editor; a selection adds "Copy" and "Copy as markdown quote". `j` / `k`
or the arrows move, `Enter` or a click chooses, the first letter of an entry
chooses it when no other begins with it, and `Esc` or a click outside closes
the menu.

Two chat panes can show two sessions side by side, each with its own
transcript, draft and queue. The chat pane in focus is the one you write to and
the one keys, voice and a paste go to; the other shows its session as it was,
and a click or `Ctrl+W` on it puts it in use. Neovim, when on, draws only the
chat pane in use.

What you select in one pane, the others show. Select a step in the work view
and the chat scrolls to its first tool call while the changes view shows only
the files that step changed (its title says `of implement`); select a tool call
in the chat and the work view moves to its step and the changes view to its
file. Only your own moves select: new output does not, and a pane that follows
does not move the others in turn. A pinned pane (`pinned` in its title) keeps
what it shows; `tui.windows.follow: false` turns following off.

A layout arranges a whole tab at once: `chat` (the chat alone), `work` (the
chat and the work view), `review` (the chat, and the changes view over the work
view) and `oversee` (the chat, and the work view over the attention view).
`Ctrl+W Space` goes through them, and the palette lists each as "Layout:
review". A layout keeps the panes the tab already has when it names their
views, with their place in what they show, and closes the others; a chat pane
that closes stops nothing. "Save layout as" (`Ctrl+W S`) asks for a name
(it proposes one) and writes the tab's arrangement under
`tui.windows.layouts` in your user configuration file, where it is a choice
at once; a name that is a layout already is replaced only after you say `y`.
sven writes that file whole, as block YAML with each key on its own indented
line, so comments in it are not kept.

sven starts as you left it in the project: the same tabs, panes, pins and pane
in focus, and the conversation you were in. It keeps this in the project's
`.sven/state/` (or `.agents/sven-state/`), a folder it makes only inside a
`.sven` or `.agents` that is already there, with a `.gitignore` so git never
sees it; elsewhere it keeps it in its own state directory. It holds view names,
conversation ids and which pane had focus, never what a conversation says. A
prompt or `--resume` on the command line opens that conversation instead;
`--layout review` or `tui.windows.start: review` starts with a layout. A
conversation that is gone opens a new one, and sven says so.

With two tabs or more, the tab line under the status line names each by its
number: the shown one in brackets (`[2 work]`), and a tab that waits for you
with `!` after its name. A click on a name shows that tab. Closing the last
pane of a tab closes the tab and shows the one you were in before. With
`tui.windows.open: tab` each view opens in a tab of its own, one screen at a
time, and its key again goes back.

---

### Scrolling and navigation (chat pane)

First move focus to the chat pane with `Ctrl+W K` (once more for each panel
between the input box and the chat).

| Key | Action |
|-----|--------|
| `j` / `↓` | Move the highlight to the next entry |
| `k` / `↑` | Move the highlight to the previous entry |
| `Tab` / `Enter` | Expand or collapse the highlighted entry (`Enter` on a message edits it) |
| `l` / `→` | Expand; on an expanded run, move into it |
| `h` / `←` | Collapse; on a collapsed tool, fold its run back up |
| `o` | Open the highlighted entry in full in the viewer |
| `J` / `K` | Scroll down / up one line |
| `Ctrl+D` / `Ctrl+U` | Scroll half a page down / up |
| `g g` / `G` | Jump to the very top / bottom |
| `y` / `Y` | Copy the highlighted entry / the whole chat to the clipboard |
| `?` | Show the chat-pane shortcuts |

`PgUp` and `PgDn` scroll the chat a full page while the chat or the input box has focus.
While you are scrolled up, the view stays on what you are reading: output that
arrives, and tools above you that finish or are expanded, do not move it. The
bottom row says how many lines are below (`↓ 23 lines below · G to follow`);
`G`, or scrolling to the end, follows the output again.
Dragging with the mouse selects text, which is copied when you release.

In every pane, the chat included (its transcript, each box of a long tool
result and its input box), dragging selects the text of the area where the
drag began and never crosses into another area or pane. A box of a long result
is an area of its own: a selection in the transcript leaves out the box's rules
and scrollbar and its lines, and a selection that begins in the box stays in it
and scrolls it. In the chat, a double or triple click only selects; it does not
also expand or collapse the entry under it. Past its edge the selection
stops there, and held above or below it the pane scrolls on, faster farther
out. In the other panes (the viewer, the work, attention and library views and the
changes view's list and diff) the same holds: past its edge the selection
stops there, and held above or below it the pane scrolls on, faster farther
out. On release the text is copied, and a toast says how much. A double click
selects and copies the word under the pointer, a triple click the line. The
selection stays shown until the next press, `Esc`, or a change of the text
under it. A copy goes to the terminal's clipboard (OSC 52), in tmux's own form
inside tmux; one larger than 100 000 bytes (`tui.clipboard.osc52_max`) is not sent, and the toast says so.
To use your terminal's own selection instead, hold `Shift` while you drag
(most terminals keep that for themselves).

`Ctrl+O` in the input box (or `Space f` in the conversation, vim profile,
or `/attach`, or `@` at the start of a word) opens the attachment picker: "This computer" lists the files of the folder
sven started in that match what you type, and "Browse…" opens the file dialog.
After `@`, the name of what you choose takes the `@`'s place in your sentence;
`Esc` leaves what you typed.
Signed in (`sven auth login`), the picker also lists what the server you
signed in to offers for what you type, each kind under its heading (your
knowledge, your files, your conversations: what its own web input box
offers); it asks again as you type. Without a sign-in it says what a sign-in
adds. A chosen item shows above the input box with its title; `Backspace` at
the start of the input takes off the last one. When you send, sven reads each
item's content from the server into a file under `sven/pastes/attached/` and
the message names the item and that file, so a local model can read it too;
an item that cannot be read stops the send, says why, and keeps your text and
the items.
The dialog lists a folder, folders first; the arrows move, `Enter` or a click
on the highlighted entry opens a folder or chooses a file, `Backspace` on an
empty name line goes up, `~` goes home, `Tab` completes, `Alt+.` shows hidden
entries and `Esc` closes. The library's menu exports a conversation as ATIF
through the same dialog, proposing its title as the name, and a copy too large
for the terminal's clipboard offers the viewer or a file. Saving onto a file
that exists asks first.

The keyboard selects too. In the vim profile `v` starts a selection at the
view's cursor and `V` one of whole lines; `h` `j` `k` `l`, `w` `b`, `0` `$`,
`g g` `G` and `Ctrl+D` `Ctrl+U` move its end, the pane scrolling with it; `y`
copies it and `Esc` ends it. In the chat it starts at the highlighted entry, or
at the first shown line of a result's box once `l` has entered it (the input box
is selected with the mouse). In the cua profile `Shift` with an arrow starts and
extends one (in the chat `Shift+Left` / `Shift+Right` start it, or `Alt+v`;
`Shift+Up` / `Shift+Down` still scroll until it has started), `Shift+Home` / `Shift+End` go to the ends of the line, and
`Ctrl+Shift+C` copies. A selection by keys gives the same text as the same
range selected with the mouse.

---

### Tools in the chat

The highlight visits what is drawn: messages, the header of a run of tools,
and - once the run is expanded - each tool in it. Clicking an entry
highlights it and expands or collapses it, the same as `Tab`.

```
▸ Ran 3 tools · 0.4s                  collapsed run

▾ Ran 3 tools · 0.4s                  expanded run
  ▾ ▶ read_file  src/auth.rs  ✓  0.1s   expanded tool: its arguments,
      src/auth.rs                       then its output
      use crate::tokens;
      … 2413 more lines · o: open in viewer
  ▸ $ shell  cargo test  ✗  0.3s      collapsed tool
```

While a tool runs, its row shows a moving marker and the time so far, the
run's header names the tool that is running, and an expanded tool shows the
newest output it has streamed. The row of a `task` call - a subagent - also
shows the tokens that agent has used. Every expanded entry is at most one chat pane
tall, so expanding a large file or log never pushes the conversation out of
reach; `o` opens the whole of it in the full-screen viewer, and closing the
viewer returns to the chat exactly where it was.

A tool whose result names typed objects - a loop, a run, an artifact, a
repository, code changes, or an object of another service - shows each as a
card under its row: `◆`, the kind, the title, a summary and its state in a
word. `o` on the tool opens it with each card in full: its fields, its link
and the actions it offers.

An expanded tool whose result is longer than 12 lines (`tui.chat.result_lines`)
shows it in a box of that many rows, with the count of lines in its top rule and
a scrollbar at its right. The wheel over the box scrolls it, and at its end the
conversation. On the tool, `l` or `→` goes into the box: `j` / `k` or the arrows
scroll it by a line, `Ctrl+D` / `Ctrl+U` or `PgDn` / `PgUp` by half a box,
`g g` / `G` or `Home` / `End` to its ends, `y` copies the whole result, `Enter`
or `o` opens it in the viewer, and `h`, `←` or `Esc` leaves. A running tool's box
follows its newest output until you scroll it. The scrollbar is never copied.

---

### Search

Press `/` in the chat pane to open the search bar at the bottom of the screen.
Type a query; the view jumps to the match.

| Key | Action |
|-----|--------|
| `/` | Open search |
| `↓` / `↑` | In the search bar: the next / previous match |
| `n` / `N` | After the search bar closed: the next / previous match |
| `Esc` or `Enter` | Close search and stay on the current match |

---

### Editing, removing and rerunning messages

With an entry highlighted in the chat pane:

| Key | Action |
|-----|--------|
| `e`, `Enter` or `F2` | Edit it: its text moves to the input box. `Enter` confirms, `Esc` cancels and restores the original. (`Enter` edits only messages; on anything else it expands or collapses.) |
| `d` or `F8` | Truncate the chat from this entry onward |
| `x` | Remove only this entry (and its paired tool call or result) |
| `r` | Truncate to just before this entry and send the conversation to the agent again |

Confirming an edit of one of your messages replaces it, drops everything after it,
and runs the agent from the edited message.

---

### The queue panel

A message you send while the agent is working appears in a panel above the input
box. When the turn ends, everything queued is sent together as one message (a
message that switches the model or mode starts a message of its own). Press `q`
in the chat pane to focus the panel.

| Key | Action |
|-----|--------|
| `↑` / `↓` or `k` / `j` | Select a queued message |
| `e` | Edit the selected message |
| `Enter` or `f` | Send it now: the running turn takes it after the tool call in flight, before its next step, without stopping. If the turn ends first it is sent next. A message that switches the model or mode stops the turn instead |
| `s` | Send it when the agent is idle |
| `d` or `Delete` | Delete it |
| `Esc` or `q` | Return to the input box |

---

### Subagents

While the session has subagents (started by the `task` tool), the chat's title
says how many run (`Chat · 2 agents`). Press `Ctrl+W A` (or `F7`) to open the
work view beside the chat: the agents are rows of it, with their task and
state, after the runs. Select one with `↑` / `↓` or `k` / `j` and press `Enter`
to show that agent's own session, its transcript, live, in the chat. A task's
row in the chat shows how many tokens its agent used.

---

### Voice dictation

Press `Ctrl+G` in the input box to dictate instead of typing. While it listens
the input box shows a `listening` label with a small level meter, and the text
of the phrase you are speaking appears dimmed above your text, revised about
once a second. When you pause, the phrase is transcribed once more and its
final text is inserted at the cursor, joined to what precedes it with one
space. Dictation only ever fills the input box: sending the message is still
your `Enter`. Text goes to the session that was active when you started
listening, even if you switch sessions meanwhile.

`Ctrl+G` again stops listening; phrases already spoken are still transcribed,
and a further `Ctrl+G` during that gives up on them. Listening stops by itself
after 30 seconds without speech and after 10 minutes. A missing microphone, a
refused request (an expired key, no balance) or a network failure stops it with
a message at the bottom of the screen.

Speech is sent to a transcription service as short Ogg/Opus recordings
(`POST {base_url}/audio/transcriptions`), by default the sven service you are
signed in to (`sven auth login`). Every request, provisional ones included, is
billed by the second of audio; turn `tui.voice.live_preview` off to send one
request per phrase. Point `tui.voice.provider` at one of your `providers:`
entries to use another OpenAI-compatible server (a local one, say). See
[`tui.voice`](../reference/configuration.md#tui).

Voice input is a build feature (`voice`, on by default; it needs the ALSA
development headers and `cmake` to build on Linux). In a build without it,
`Ctrl+G` says so.

---

### The viewer

Press `Ctrl+T` to open the chat history in the viewer, a pane beside the chat
(`Ctrl+W z` draws it alone), which is useful for reading long responses or code
blocks. It scrolls like `less`: `j` / `k`, `Ctrl+D` /
`Ctrl+U`, `Space`, `PgUp` / `PgDn`, `gg` / `G`, and `/` to search. `Esc` or `q`
closes it. The inspector commands (`/skills`, `/tools` and the others below) show
their output in the same kind of pane. Each viewer has its own search.

---

### Neovim integration

By default the chat pane is plain ratatui. Pass `--nvim` to embed a Neovim
instance as the chat buffer instead:

```sh
sven --nvim
```

This needs `nvim` on your `PATH`. The chat pane then has full Neovim editing
and motions, `:q` or `:qa` quits sven, and `Ctrl+Enter` in the chat pane submits
the buffer content as a message.

---

## Modes and approval

The status bar shows the current mode. `F4` cycles
`research → plan → agent`; `/mode <name>` sets one directly. The
change applies from the next message. Start with a mode using `--mode`.

At its first start, sven asks if it works with or without a question before each
command and change, and keeps the answer as `agent.approval`. With `manual`, or
`--approval manual` for one run, each call that is not read-only opens a `yes` / `no` modal
first. The full rules for both are in [Agents and modes](../concepts/agents.md), and
how to work without losing something in [Use sven safely](safe-use.md).

---

## Sessions

Each conversation is a **session**: its own history, agent task, model and mode.
`/new` starts an empty session using the model from your configuration and the
`agent` mode. The previous session is saved and keeps running in the background if
a turn was in progress. `/resume` (or `Ctrl+R`) opens the session library, the
saved sessions newest first. Each row shows the title, its state (`needs you`
when something waits in an open session), when it was last active, the
directory it worked in, where it was started (`terminal`, `headless`) and its
labels; on a wide terminal a preview shows the selected session's goal, its
latest words and what waits in it. `↑` / `↓` or `j` / `k` select, `Enter` opens
the session in a chat pane of its own beside the pane you came from (a session a
chat pane shows already gets focus instead), `e` shows it in the chat pane you
came from, and `Esc` or `q` closes the library. `/` searches titles, labels and
directories, `f` steps the state filter (chats, all chats, needs you, active, completed, archived; "chats" leaves the archived ones of a server out) and `a` archives the conversation under the cursor, or the marked ones, or takes an archived one out of the archive,
`h` shows only this directory's sessions. `Space` marks a session; `l` labels
the selected one (or adds labels to the marked ones), `r` renames, `y` forks it
into a new session with its history, and `d` deletes the selected or marked
sessions with their journals after you confirm with `y`. An open session is
not deleted.

Signed in (`sven auth login`), the library also lists your account's
conversations on the server, beside the saved ones (their origin is
`server`). Opening one attaches the terminal to it: the server's record is
shown, what you type goes to the conversation there, and the machine it runs
on answers, as in the web app. The terminal keeps no file of it; it is
renamed, labelled, forked and deleted in the web app. `sven rc attach --tui
<id>` opens a conversation of the server the same way.

Signed in, `/new --on` lists the places a new conversation can run in, and
`/new --on <place>` starts one there that every surface shows. `here` is this
computer: a new session that runs in the terminal and is recorded on the server
from its first entry, as `/share` records one. Any other place is one the server
lists (an environment of your account, or a directory on one of your
computers; type its whole name, or a part that names only one): the
conversation is made there and the terminal attaches to it as it does to one
opened from the library. The server's answer arrives in the background, so the
terminal keeps taking keys meanwhile. Signed out, the command says to run
`sven auth login --server URL`; a server that does not offer places says to
update it.

A session the terminal records on the server (`sven rc share`, or a terminal
signed in with recording on) takes messages from the web app and other
surfaces too. A message written there waits in the terminal's input box, as
"Name wrote: text" when someone the conversation is shared with wrote it;
press `Enter` to send it to the agent. The terminal does not send it by
itself, because the agent runs with the terminal's permissions, and only a
turn you start here has them. A decision on a tool call made there answers
the approval in the terminal, and an answer to the agent's question answers
it. The session's journal records all of it, as it records what you type.

Changing the model or mode with `/model` or `/mode` affects only the current
session, and takes effect on the next message you send.

Sessions are saved automatically after each turn as ATIF trajectory files
(`.json`) in the sven data directory, `~/.local/share/sven/sessions/` on Linux.
`sven chats` prints the exact directory.

### Resuming from the command line

List saved sessions:

```sh
sven chats            # the 20 most recent; -n N for a different count
```

```
ID (use with --resume)                  UPDATED           STATUS     TITLE
-----------------------------------------------------------------------------------------------
3f4a...                                 2026-01-15 10:42  Completed  Codebase analysis
a1b2...                                 2026-01-14 09:11  Active     Rate limiter design
```

Pass an ID, a unique prefix of one, or a path to `--resume`:

```sh
sven --resume 3f4a
```

`--resume` with no ID opens the TUI with the session list showing. Headless runs
need an explicit ID, and a headless resume appends to the same session.

### Starting with a task

In a terminal `sven "TASK"` already opens the TUI with `TASK` as its first
message; `sven --interactive "TASK"` asks for the same thing explicitly. It
is sent the way a headless run would send it (the same system prompt,
`--append-system-prompt`, sampling flags and `--run-timeout` time line). You
watch the agent work and type a correction whenever it goes wrong. With
`--output-trace FILE` the session is saved as an ATIF trajectory after every
turn; each message you typed is marked `extra.sven.origin: "human"`, so a
reader tells the task from your guidance. `--record-requests FILE` logs every
model request, as in a headless run.

### Conversation files

A conversation file is a plain-text record of a session that you can edit. See
[Quick Start](../getting-started/quickstart.md) for an introduction and
[CI and Pipelines](headless.md) for the full file format.

---

## Scripting an agent a step at a time

`sven agent step` runs an agent for exactly one turn and exits, keeping
everything durable in a state file:

```sh
sven agent step --state ./review.json "read src/lib.rs and summarise it"
sven agent step --state ./review.json "now list its public types"
```

Each command is a separate process. The agent is loaded from the file,
advanced by one step, written back, and dropped - so a shell script, a cron
job or a web handler can drive a long conversation without holding anything
open between turns.

| Flag | Meaning |
|------|---------|
| `--state <file>` | Load from and write back to this file. Omit it for a one-off step that keeps nothing. |
| `--mode <machine>` | Which machine to run (default `agent`; the other registered machines, such as `verified-task`, are accepted). Only used when starting fresh; a resumed agent keeps its own. |
| `--role <text>` | A stable system prompt for the agent. |

A step runs unattended, like every non-interactive run: every tool call the
agent makes runs without a prompt, and a question the agent asks is answered
at once ("No user is available to answer this question. Proceed on your best
judgement and state the assumption you made."). `--mode` here names a machine;
the read-only `research` and `plan` modes of the main command are not available.

A state file that exists but cannot be read is an error rather than a fresh
start: silently discarding a conversation would only show up later, as an agent
that had inexplicably forgotten everything.

To build this into your own program rather than script it, see
[the SDK](../reference/sdk.md).

## Context and compaction

Every message you send, every tool call, and every response is stored in the
conversation context. Language models have a finite context window, and when
the conversation grows long enough, older messages must be summarised to make
room for new ones.

sven tracks context usage and shows it in the status bar. Before each request,
when usage reaches `agent.compaction_threshold` of the usable input budget (0.98
by default) less the part of the window kept free for the response
(`agent.compaction_output_reserve`, 0.02), sven asks the model to write notes on
the conversation and replaces the history with them; the task and the todo list
are kept verbatim. This happens transparently, and a `context budget:` line at
the start of the session says at what size.

Compaction changes how much raw history the model sees at once; the checkpoint
carries the tasks, decisions, files and constraints forward. The full conversation
stays in the saved session.

---

## Interrupting the agent

To stop a turn in progress, press `Ctrl+C` or `Esc` in the input box, or run
`/abort`. The current turn is cancelled, partial output is kept, queued messages
stay queued, and sven returns to idle. `Ctrl+C` does not quit sven; use `/quit`.

To stop only a tool call that is taking too long, press `Ctrl+X` in the input
box: the call started last stops, the agent is told it was cancelled, and the
turn goes on without its result. In a sub-agent's session it stops that
sub-agent's call started last, and the sub-agent goes on.

---

## Slash commands

Type `/` in the input box to see all available commands. Tab completes command
names and arguments, and `Shift+Tab` cycles backwards.

### Built-in commands

| Command | Description |
|---------|-------------|
| `/new` | Start a new session. `/new --on` lists the places a conversation that every surface shows can start in; `/new --on <place>` starts one there (signed in only; see below). |
| `/resume` | Browse saved sessions and load one. |
| `/attach` | Open the attachment picker, as `Ctrl+O` does. |
| `/clear` | Clear the current session's chat history. The session stays open. |
| `/share` | Share this session with the server you signed in to (`sven auth login`), with its whole history, as `sven share` does for a saved one: it is recorded there from now on. A session recorded already is said to be. Signed out, it says to sign in first. |
| `/compact` | Summarise the conversation so far to free context, now rather than when the context is nearly full. The summary the conversation continues from is shown in the chat. Not available while a turn is running (the status bar says so). |
| `/goal <objective>` | Set a standing goal the agent keeps working toward, turn after turn, until a check you set passes, it is blocked or its turns run out. `/goal` shows it; `pause`, `resume`, `clear` and `check <command>` steer it. See [Goals](goals.md). |
| `/model <provider/name>` | Switch the model (e.g. `/model anthropic/claude-opus-4-6`). Tab-completes over the models every configured provider lists now (`providers:` entries, the active provider, providers with a stored key or a sign-in, local servers), from the served-model cache; a model an endpoint does not list is not offered, and switching to one its provider does not list is refused. Empty: grouped by provider, then maker. Typed: fuzzy-ranked, best first. `/model` alone opens the menu. Each row shows name, maker, context window and `$in / $out` per million tokens when the endpoint reported them, `local` or `remote` (a local server's driver or a local base address), what the model takes besides text (`image`, `audio`), and a green light for a model that keeps no data or an orange one for a model that may, where the endpoint says (the sven service does); `*` marks the current model. Each opening asks every provider for its list again in the background (at most once a minute each), and the models it adds appear in the open menu as soon as it answers. Takes effect on the next message. |
| `/provider <name>` | Switch provider, keeping the current model name. Takes effect on the next message. |
| `/mode <research\|plan\|agent>` | Switch the agent mode for this session. Takes effect on the next message. |
| `/abort` | Abort the current agent turn. Queued messages stay queued; partial output is kept. |
| `/think-limit [<max_tokens> [<timeout_secs>]] \| off` | Show or set the watchdog that stops a model stuck in a thinking loop. With no argument, shows the current limit. |
| `/refresh` | Re-apply the MCP server configuration and refresh skills. |
| `/skills` | Open the skills inspector, a browsable tree of loaded skills. |
| `/subagents` | Show configured subagents with their descriptions, models and paths. |
| `/peers` | Show configured subagents and active subprocess buffers. |
| `/context` | Show the agent context: project root, skill and agent counts, output buffer handles. |
| `/tools` | Show all available tools with descriptions and parameter counts. |
| `/mcp [list\|enable\|disable\|auth] [name]` | Show and manage MCP servers; `auth` starts OAuth sign-in for a server. |
| `/architect [request]` | Send a message that asks the agent to plan and specify changes and delegate the implementation to an editor agent. |
| `/quit` | Exit sven. In the Neovim buffer, use `:q` or `:qa`. |

### Custom commands

Every markdown file in a `commands/` directory (`.sven/commands/`,
`.cursor/commands/`, `.claude/commands/`, `.codex/commands/` or
`.agents/commands/`, in your project or a parent directory) is a slash command
named after its path without the `.md` extension - for example
`.sven/commands/review-code.md` → `/review-code` and
`.sven/commands/sven/plan.md` → `/sven/plan`. Submitting the command sends the
file's content as your message; any text after the command is appended as
`Task: <text>`:

```
/sven/plan analyse the authentication module
```

Every command has a namespace, shown as you type: `project:` for the project's
own, `home:` for yours, `sven:` for the commands built into sven, and the server's
name for a prompt a connected MCP server offers (`notes:summarize`). A project
command overrides one of the same name from a wider scope; the others stay
reachable by their full name (`/sven:review`). A command that cannot run here is
listed greyed, with the reason and what would make it run - for example "Move
this conversation to a cloud environment". `/refresh` finds commands, skills and
agents again.

A command file can refer to the skills, agents and loops it needs, by name or
by description, and can declare typed arguments:

```markdown
---
description: Review a change for defects
sven:
  references:
    skills: [review]
    agents: [reviewer]
  arguments:
    - name: scope
      kind: text
  needs:
    effects: [read_file]
---
Start the reviewer agent on the scope below.
```

sven finds what the references name before the turn and tells the agent; the
agent decides what to load and start. A command that refers to something that
cannot run here is greyed.

You select only commands. Skills are not slash commands - see the
[Skills](skills.md) section - and neither are subagents: a command, or your own
words, ask the agent to start one, and the agent chooses the mode it runs in
(never wider than its own).

sven comes with built-in commands, skills and agents: `/sven:review`,
`/sven:plan`, `/sven:explore`, `/sven:explain-build-log`, `/sven:zephyr/build`,
`/sven:zephyr/test` and `/sven:cra-evidence`, with the roles and skills they use.
`skills.builtin: false` in the configuration leaves them out. `sven catalog
list` shows everything with the reason for each entry that cannot run.
