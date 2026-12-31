// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use anyhow::Context;

use crate::cli::Cli;
use sven_frontend::Settings;
use sven_tui::{App, AppOptions};

/// Whether the Kitty keyboard-enhancement flags were actually pushed for this
/// run. Push/Pop is a per-terminal *stack*: pushing unconditionally (without
/// checking terminal support) and popping unconditionally on every exit path
/// used to leave the pair unbalanced whenever a path popped without having
/// pushed (or vice versa on a terminal that silently ignores the CSI), which
/// can leave the user's terminal stuck in enhanced-keyboard mode after sven
/// exits. Set once in `run_tui` right after the support probe; read by every
/// teardown path (normal exit, panic, SIGTERM/SIGINT) so each pops iff it
/// pushed.
static KEYBOARD_ENHANCEMENT_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The full-screen UI. With `agent_task` (`sven attach`), or `server` (a
/// conversation of the signed-in server, `sven rc attach --tui`, opened as
/// the library opens one), it shows a conversation running elsewhere and
/// starts nothing of its own: no local session history, no initial prompt.
pub(crate) async fn run_tui(
    mut cli: Cli,
    settings: Settings,
    agent_task: Option<sven_tui::AgentTask>,
    server: Option<sven_tui::ServiceConversation>,
) -> anyhow::Result<()> {
    let elsewhere = agent_task.is_some() || server.is_some();
    if elsewhere {
        cli.resume = None;
        cli.prompt = None;
    }
    use ratatui::crossterm::{
        event::{
            DisableMouseCapture, EnableMouseCapture, KeyboardEnhancementFlags,
            PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        },
        execute,
    };

    // `--resume <id>` resolves to the same `--trace PATH` semantics as an
    // explicit `--trace` flag (both load source and sync-after-every-turn
    // target - see `AppOptions::trace_path`'s doc comment). Bare `--resume`
    // (no id) instead opens the in-TUI session picker at startup.
    let open_resume_picker = match &cli.resume {
        None => false,
        Some(id) if id.is_empty() => true,
        Some(id) => {
            let path = sven_session_store::resolve_session_id(id)
                .with_context(|| format!("resolving session id '{id}'"))?;
            cli.trace = Some(path);
            false
        }
    };

    // Before the screen is taken: the question is asked in the plain terminal.
    // A conversation that runs elsewhere asks as its own host does.
    let approval = if elsewhere {
        cli.approval.unwrap_or_default()
    } else {
        super::first_approval::resolve(cli.approval, settings.runtime.agent.approval)?
    };

    // The window state of this project (SL-SPEC-012 13.2), read before the
    // conversation is chosen: when the command line asks for none and names
    // no layout, the conversation the terminal was left on comes back, by
    // reading the session store and nothing more (RST-10, RST-11). An
    // attached UI keeps no window state.
    let windows = if elsewhere {
        None
    } else {
        let start = std::env::current_dir().unwrap_or_default();
        sven_tui::WindowStore::locate(
            &start,
            sven_roots::home_dir().as_deref(),
            sven_roots::state_dir().as_deref(),
        )
        .map(|store| {
            let restored = store.read();
            let conversation_asked = cli.prompt.is_some()
                || cli.resume.is_some()
                || cli.trace.is_some()
                || cli.load_trace.is_some();
            let named = cli.layout.is_some() || settings.tui.windows.start != "last";
            let mut missing = 0;
            if let (false, false, Ok(Some(state))) = (conversation_asked, named, &restored) {
                if let Some(id) = state.conversation() {
                    match sven_session_store::resolve_session_id(id) {
                        Ok(path) => cli.trace = Some(path),
                        Err(_) => missing = 1,
                    }
                }
            }
            sven_tui::WindowsStart {
                store,
                restored,
                layout: cli.layout.clone(),
                conversation_asked,
                missing,
            }
        })
    };

    // Install a panic hook that restores the terminal to a usable state before
    // printing the panic message.  Without this, a panic while in raw-mode /
    // alternate-screen leaves the terminal permanently garbled.
    // Use stdout (same fd as ratatui) - stderr may be redirected to /dev/null
    // below so escape sequences written there would never reach the terminal.
    {
        use ratatui::crossterm::{
            event::{DisableMouseCapture, PopKeyboardEnhancementFlags},
            execute,
            terminal::{disable_raw_mode, LeaveAlternateScreen},
        };
        let original_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = disable_raw_mode();
            if KEYBOARD_ENHANCEMENT_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
            }
            let _ = execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture,);
            original_hook(info);
        }));
    }

    let terminal = ratatui::init();
    // Setup escape sequences go to stderr.  ratatui owns stdout (via its
    // CrosstermBackend) and may buffer/reorder writes; using the independent
    // stderr fd avoids that.  Stderr still points to the real terminal here
    // because the dup2 redirect below has not happened yet.
    let _ = execute!(std::io::stderr(), EnableMouseCapture);

    // Push the Kitty keyboard-enhancement flags exactly once, and only on a
    // terminal that actually implements the protocol. This used to be pushed
    // unconditionally here AND a second time in `sven_tui::App::run` (on
    // stdout), against a single Pop below - an imbalanced stack that could
    // leave a legacy `ESC [ A`-style arrow-key sequence half-parsed as a
    // literal character on terminals that don't support the protocol at all
    // (the flags are silently ignored, so sven still relies on the raw
    // escape-timeout heuristic it would otherwise disambiguate away), and
    // could leave the terminal wedged in enhanced mode after an unclean exit.
    // `KEYBOARD_ENHANCEMENT_ACTIVE` records the outcome so every teardown
    // path (normal exit, panic, SIGTERM/SIGINT) pops iff this pushed.
    //
    // REPORT_ALL_KEYS_AS_ESCAPE_CODES makes even plain Enter arrive as
    // `\x1b[13u`, ensuring every Enter variant carries its modifiers (plain
    // Enter = no modifiers, Shift+Enter = modifier 2, etc.) and is parsed by
    // crossterm as a distinct event.
    let keyboard_enhanced =
        ratatui::crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false);
    if keyboard_enhanced {
        let _ = execute!(
            std::io::stderr(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                    | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
            )
        );
    }
    KEYBOARD_ENHANCEMENT_ACTIVE.store(keyboard_enhanced, std::sync::atomic::Ordering::SeqCst);

    // Redirect stderr to /dev/null (or SVEN_LOG_FILE) AFTER setup is done.
    // From this point on stderr is a sink; all cleanup escape sequences use
    // stdout instead (see below).  This is the defence against subprocess
    // output corrupting the TUI: any process that inherits our stderr fd
    // writes to /dev/null instead of the raw terminal.
    // Tracing is already suppressed via LevelFilter::OFF above; this catches
    // anything else (dynamic libraries, C extensions, etc.).
    #[cfg(unix)]
    {
        use std::os::unix::io::IntoRawFd;
        let sink_path = std::env::var("SVEN_LOG_FILE").unwrap_or_else(|_| "/dev/null".to_string());
        if let Ok(f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&sink_path)
        {
            unsafe {
                let fd = f.into_raw_fd();
                libc::dup2(fd, libc::STDERR_FILENO);
                libc::close(fd);
            }
        }
    }
    // On non-Unix platforms (e.g. Windows), stderr redirection via dup2 is not
    // available without platform-specific APIs. Tracing is suppressed via
    // LevelFilter::OFF above, which is sufficient for TUI mode.
    #[cfg(not(unix))]
    {
        let _ = std::env::var("SVEN_LOG_FILE");
    }

    // Spawn a background task that listens for SIGTERM / SIGINT from the OS
    // (e.g. `kill <pid>` or systemd shutdown).  These signals bypass the
    // normal Rust panic/drop machinery, so we must handle them explicitly to
    // restore the terminal before the process exits.  In raw-mode, Ctrl-C is
    // received as a key event and handled by the TUI; real SIGINT only arrives
    // when the process is sent the signal from outside.
    // Uses stdout for all escape sequences (stderr is now /dev/null).
    tokio::spawn(async move {
        use ratatui::crossterm::{
            event::{DisableMouseCapture, PopKeyboardEnhancementFlags},
            execute,
            terminal::{disable_raw_mode, LeaveAlternateScreen},
        };
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm = match signal(SignalKind::terminate()) {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut sigint = match signal(SignalKind::interrupt()) {
                Ok(s) => s,
                Err(_) => return,
            };
            tokio::select! {
                _ = sigterm.recv() => {}
                _ = sigint.recv()  => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = disable_raw_mode();
        if KEYBOARD_ENHANCEMENT_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen, DisableMouseCapture,);
        std::process::exit(1);
    });

    // Resolve trace paths for TUI: --load-trace feeds initial history; output
    // goes to --output-trace (or --trace which combines both). This is the
    // ONE session-persistence flag family for the TUI - loaded and saved as
    // a native ATIF trajectory (see `crates/tui/src/app/mod.rs`/`chat_ops.rs`).
    // An attached UI shows a conversation the server keeps; nothing of it is
    // loaded from or saved to this machine's session history.
    let (trace_load_path, trace_save_path) = if elsewhere {
        (None, None)
    } else {
        (
            cli.effective_load_trace()?.cloned(),
            cli.effective_output_trace().cloned(),
        )
    };

    let mode = cli.agent_mode(settings.runtime.agent.default_mode);
    let launch = sven_frontend::agent::SessionLaunch {
        append_system_prompt: cli.append_system_prompt.clone(),
        decoding: cli.decoding().map_err(super::UsageError)?,
        run_timeout: cli
            .run_timeout
            .filter(|secs| *secs > 0)
            .map(std::time::Duration::from_secs),
        journal_root: Some(sven_session_store::journal_dir()),
        conversation: None,
        observe_journal: None,
        share_journal: None,
        conversation_loop: None,
        loop_hosting: None,
        server_instructions: None,
        servers_settled: None,
        mcp_tools_wait_ms: None,
    };
    // An interactive session is local (SL-SPEC-014 LOC-1): it goes to the
    // server only when the person asks with `--share` or their own `tui.record`
    // key, or later with `/share` (TUI-33). An attached UI shows a
    // conversation the server keeps already.
    #[cfg(feature = "network")]
    let login = sven_remote::login::load().ok().flatten();
    #[cfg(feature = "network")]
    let record_choice = if elsewhere {
        super::recording::RecordChoice::Local
    } else {
        super::recording::record_choice(cli.share, settings.tui.record, login.as_ref())?
    };
    let agent_task_attached = elsewhere;
    #[cfg(feature = "network")]
    let recordings = match (agent_task_attached, login) {
        (false, Some(login)) => {
            let directory = std::env::current_dir()
                .and_then(|d| d.canonicalize())
                .unwrap_or_default();
            Some(super::recording::SessionRecordings::new(
                login,
                "terminal",
                cli.label
                    .iter()
                    .chain(&settings.tui.labels)
                    .cloned()
                    .collect(),
                directory,
                sven_session_store::journal_dir(),
                matches!(record_choice, super::recording::RecordChoice::Shared { .. }),
            ))
        }
        _ => None,
    };
    // Every conversation holds its loop itself, on this computer's journal and
    // with no account (SL-SPEC-014 TRM-8).
    #[cfg(feature = "network")]
    let launch = sven_frontend::agent::SessionLaunch {
        loop_hosting: terminal_loop_hosting(),
        ..launch
    };
    #[cfg(feature = "network")]
    let launch = sven_frontend::agent::SessionLaunch {
        observe_journal: recordings
            .as_ref()
            .map(super::recording::SessionRecordings::observer),
        share_journal: recordings
            .as_ref()
            .map(super::recording::SessionRecordings::sharer),
        ..launch
    };
    let opts = AppOptions {
        mode,
        approval,
        initial_prompt: cli.prompt,
        no_nvim: !cli.nvim,
        model_override: cli.model,
        trace_path: trace_save_path,
        load_trace_path: trace_load_path,
        open_resume_picker,
        agent_task,
        launch,
        presence_activity: None,
        attach_service: None,
        service_conversations: None,
        open_server_conversation: server,
        from_elsewhere: None,
        // no-color.org: present and not empty turns colour off.
        no_color: std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        // A copy passes through tmux to the terminal only in tmux's form.
        in_tmux: std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()),
        windows,
        record: None,
    };
    // What the status bar says of the record from the start (SEC-3).
    #[cfg(feature = "network")]
    let opts = AppOptions {
        record: match &record_choice {
            _ if agent_task_attached => None,
            super::recording::RecordChoice::Shared { .. } => Some("shared".to_string()),
            super::recording::RecordChoice::Local => Some("local".to_string()),
        },
        ..opts
    };
    #[cfg(not(feature = "network"))]
    let opts = AppOptions {
        record: (!elsewhere).then(|| "local".to_string()),
        ..opts
    };
    // The person at this CLI is present, told with the computer's sign-in.
    #[cfg(feature = "network")]
    let presence = sven_remote::presence::start_signed_in(sven_control::presence::ClientKind::of(
        sven_control::presence::Surface::Tui,
    ));
    // The picker offers the signed-in server's items (SL-SPEC-012 ATT-2).
    // What a person does on another surface for a recorded session reaches
    // the terminal (SL-SPEC-004 TUI-28).
    #[cfg(feature = "network")]
    let opts = AppOptions {
        from_elsewhere: recordings
            .as_ref()
            .and_then(super::recording::SessionRecordings::take_elsewhere)
            .map(forward_elsewhere),
        ..opts
    };
    #[cfg(feature = "network")]
    let opts = AppOptions {
        attach_service: super::attach_items::signed_in(),
        // The library lists the account's conversations (SL-SPEC-004 TUI-26).
        service_conversations: super::service_conversations::signed_in(),
        ..opts
    };
    #[cfg(feature = "network")]
    let opts = AppOptions {
        presence_activity: presence
            .as_ref()
            .map(sven_remote::presence::Presence::activity),
        ..opts
    };

    let app = App::new(settings, opts).map_err(anyhow::Error::msg)?;
    let result = app.run(terminal).await;
    #[cfg(feature = "network")]
    if let Some(presence) = presence {
        presence.end().await;
    }
    #[cfg(feature = "network")]
    if let Some(recordings) = recordings {
        recordings.finish().await;
    }

    if KEYBOARD_ENHANCEMENT_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();

    result
}

/// The loop host each conversation of this terminal gets: kept beside the
/// terminal's other local state, never on a server.
#[cfg(feature = "network")]
fn terminal_loop_hosting() -> Option<sven_frontend::loop_hosting::LoopHosting> {
    let dir = sven_roots::data_dir()?.join("sven").join("terminal-loops");
    let store = sven_remote::SessionStore::new(dir);
    Some(sven_frontend::loop_hosting::LoopHosting(
        std::sync::Arc::new(move |seed| sven_remote::host::open_local(seed, store.clone())),
    ))
}

/// The recorder's actions from another surface, as the terminal takes them.
#[cfg(feature = "network")]
fn forward_elsewhere(
    mut from: tokio::sync::mpsc::UnboundedReceiver<sven_remote::recorder::Elsewhere>,
) -> tokio::sync::mpsc::UnboundedReceiver<sven_tui::FromElsewhere> {
    use sven_remote::recorder::Elsewhere;
    let (to, taken) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(done) = from.recv().await {
            let done = match done {
                Elsewhere::Message {
                    session,
                    text,
                    author,
                } => sven_tui::FromElsewhere::Message {
                    session: session.to_string(),
                    text,
                    author,
                },
                Elsewhere::Decision {
                    session,
                    call_id,
                    approved,
                } => sven_tui::FromElsewhere::Decision {
                    session: session.to_string(),
                    call_id,
                    approved,
                },
                Elsewhere::Answer {
                    session,
                    id,
                    answer,
                } => sven_tui::FromElsewhere::Answer {
                    session: session.to_string(),
                    id,
                    answer,
                },
            };
            if to.send(done).is_err() {
                return;
            }
        }
    });
    taken
}
