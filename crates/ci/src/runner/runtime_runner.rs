// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Kernel-based CI runner that drives a single session to completion.
//!
//! This is the HSM-era replacement for [`super::CiRunner`]. It:
//!
//! 1. Opens a kernel session through the frontend's [`SessionController`]
//!    in the reactive `agent` mode (the streaming, native-tool-calling coding
//!    agent), answering every human gate at once - nobody is there to ask
//!    in CI.
//! 2. Receives the session's [`AgentEvent`] stream.
//! 3. Posts the initial [`Event::UserMessage`] from the step prompt.
//! 4. Bridges every [`UiEvent`] to CI output: assistant text → stdout,
//!    diagnostics (thinking, tool progress, usage, errors) → stderr.
//! 5. Returns exit code 0 when the turn completes, non-zero on error/timeout.

use std::sync::Arc;
use std::time::Instant;

use anyhow::Context as _;
use sven_bootstrap::Config;
use sven_bootstrap::RuntimeContext;
use sven_bootstrap::TimeBudget;
use sven_frontend::{SessionController, SessionOptions, SessionSpec};
use sven_hsm::UiEvent;
use sven_model::Message;
use sven_session_store::trace_session::StepAssembler;
use sven_vocab::AgentMode;

use crate::call_records::CallRecords;
use crate::ledger_output::LedgerOutput;
use crate::output::{finalise_stdout, write_progress, write_stderr};
use crate::runner::outcome::{exit_code_for_verified_task, verdict_from_context};
use crate::runner::ui_output::{
    close_sven_section, handle_ui_event, print_total_usage, write_trajectory, CiOutState,
};
use crate::runner::{
    EXIT_AGENT_ERROR, EXIT_BUDGET_EXHAUSTED, EXIT_NEEDS_HUMAN, EXIT_STOPPED_WITHOUT_CONCLUSION,
    EXIT_SUCCESS, EXIT_TIMEOUT, EXIT_VALIDATION_ERROR,
};

// ── RuntimeRunner ─────────────────────────────────────────────────────────────

/// Headless CI runner backed by the HSM kernel.
///
/// Runs exactly one prompt and waits for the reactive agent turn to finish,
/// answering every human gate at once. JSONL
/// piping and the other full-runner features continue to live in [`super::CiRunner`]; this runner is the
/// single-prompt kernel path.
pub struct RuntimeRunner {
    config: Arc<Config>,
}

/// Options for a single kernel-driven CI run.
#[derive(Debug)]
pub struct RuntimeRunnerOptions {
    /// Mode string (e.g. `"agent"`, `"verified-task"`) - selects which kernel
    /// machine runs. `Self::kernel_mode` collapses `Plan`/`Research`/`Agent`
    /// to the same "agent" machine string; `agent_mode` below is what
    /// actually differentiates their PERMISSION policy.
    pub mode: String,
    /// The original interactive [`AgentMode`], the permissions the session
    /// runs under. Without this, `--mode plan`/`--mode research` would run
    /// with full write permissions -- see the identical field on
    /// `crate::kernel_agent::KernelAgent`.
    pub agent_mode: AgentMode,
    /// The single user prompt to execute.
    pub prompt: String,
    /// Prior conversation history to seed into the kernel thread before the
    /// prompt is posted. Used to replay a piped prior-conversation document
    /// (`sven '...' | sven --stdin 'next task'`) as context. Empty for a fresh run.
    pub history: Vec<Message>,
    /// Project root (used for checkpoint path, audit log, etc.).
    pub project_root: Option<std::path::PathBuf>,
    /// Per-run timeout in seconds (`0` = unlimited). When unset, the per-step
    /// timeout and then `agent.max_run_timeout_secs` bound the run.
    pub timeout_secs: Option<u64>,
    /// Per-step timeout in seconds (`0` = unlimited); for a single-turn kernel
    /// run, the fallback bound when no per-run timeout is supplied.
    pub step_timeout_secs: Option<u64>,
    /// Cumulative token budget for the run. When the running total of input +
    /// output tokens reaches this value the run stops with
    /// [`EXIT_BUDGET_EXHAUSTED`](crate::runner::EXIT_BUDGET_EXHAUSTED). `None` means unlimited (mirrors the legacy
    /// runner's `--max-tokens`).
    pub max_tokens_budget: Option<u64>,
    /// Extra text appended to the composed system prompt (mirrors the legacy
    /// runner's `--append-system-prompt`). `None` leaves the prompt unchanged.
    pub append_system_prompt: Option<String>,
    /// Suppress Sven's built-in system prompt (`--no-system`). See
    /// `sven_turn::AgentRuntimeContext::build_system_message` for exact
    /// semantics when combined with `append_system_prompt`.
    pub no_system: bool,
    /// Disable all tools for this session (`--no-tools`): no tool schemas are
    /// sent to the model and any tool call is refused.
    pub no_tools: bool,
    /// Verbosity level (0 = minimal, 1 = verbose, 2+ = trace).
    pub trace_level: u8,
    /// Print one `[sven:ledger]` JSON line to stderr per model request
    /// (`--token-ledger`). The ledger is recorded in the trajectory either way.
    pub token_ledger: bool,
    /// Take the whole prompt, verbatim, as the objective of a goal with these
    /// terms (`--goal-turns`, `--goal-check`), instead of reading a `/goal`
    /// line from it. The run is then a goal run exactly as one started by
    /// that line. A prompt that is itself a `/goal` line is refused.
    pub goal: Option<GoalTerms>,
    /// Where the run's trajectory is written (`--output-trace`); without it,
    /// the project's automatic log (`.sven/logs/`), when there is one.
    pub output_trace: Option<std::path::PathBuf>,
    /// How every request of the run is sampled and whether the sampled
    /// tokens are asked for (`--temperature`, `--top-p`, `--top-k`, `--seed`,
    /// `--logprobs`).
    pub decoding: sven_frontend::Decoding,
    /// Where the run's journal is kept, named by its trajectory file's stem
    /// (else a fresh id); `None` keeps none.
    pub journal_root: Option<std::path::PathBuf>,
    /// Told of the run's journal as it opens (`--share`).
    pub observe_journal: Option<sven_frontend::agent::JournalObserver>,
}

/// The terms of a goal whose objective is a headless run's whole prompt.
#[derive(Debug)]
pub struct GoalTerms {
    /// The goal turns it gets: `1..=500`, or no limit.
    pub max_turns: sven_vocab::goal::TurnBudget,
    /// The command that decides it, if completion is not the agent's report.
    pub check: Option<sven_vocab::goal::GoalCheck>,
}

impl RuntimeRunner {
    pub fn new(config: Arc<Config>) -> Self {
        Self { config }
    }

    /// Map a caller mode string to a registered kernel mode. Unknown / coding
    /// modes resolve to the reactive `agent` machine.
    fn kernel_mode(mode: &str) -> &'static str {
        match mode {
            "verified-task" => "verified-task",
            _ => "agent",
        }
    }

    /// Run the kernel to completion and return an exit code.
    ///
    /// - `0` → the turn completed.
    /// - `1` → an error occurred.
    /// - `124` → timeout expired before completion.
    pub async fn run(&self, opts: RuntimeRunnerOptions) -> i32 {
        match self.run_inner(opts).await {
            Ok(code) => code,
            Err(e) => {
                write_stderr(&format!("[sven:fatal] RuntimeRunner failed: {e:#}"));
                EXIT_AGENT_ERROR
            }
        }
    }

    async fn run_inner(&self, opts: RuntimeRunnerOptions) -> anyhow::Result<i32> {
        // Discover the project context file (`.sven/context.md` or `AGENTS.md`)
        // and inject it, matching the legacy runner's behaviour so headless
        // agents pick up project instructions. Skipped under `--no-system`:
        // it is only ever consumed by the built-in system prompt (see
        // `AgentRuntimeContext::build_system_message`), which `--no-system`
        // bypasses entirely, so reading and logging it would be pure waste.
        let project_context_file = if opts.no_system {
            None
        } else {
            opts.project_root
                .as_ref()
                .and_then(|r| sven_workspace::find_project_context_file(r))
        };
        if let Some(path) = &project_context_file {
            write_stderr(&format!(
                "[sven:info] Project context file found at {} (referenced, not auto-loaded)",
                path.display()
            ));
        }

        // The deadline is enforced per `recv` rather than by racing the whole
        // drive loop in a `select!`: dropping that future on timeout would
        // take `state` - and with it the trajectory accumulated so far - down
        // with it, leaving a timed-out run with no record at all. It is fixed
        // before the session is built so that the model is told the same
        // budget the run is held to.
        let started = Instant::now();
        let deadline = super::deadline::run_deadline(
            started,
            opts.timeout_secs.or(opts.step_timeout_secs),
            self.config.agent.max_run_timeout_secs,
        );

        let runtime_ctx = RuntimeContext {
            project_context_file,
            append_system_prompt: opts.append_system_prompt.clone(),
            no_system: opts.no_system,
            no_tools: opts.no_tools,
            time_budget: deadline.map(|by| TimeBudget::starting_now(by - started)),
            ..RuntimeContext::auto_detect_at(opts.project_root.clone())
        };

        let kernel_mode = Self::kernel_mode(&opts.mode);
        write_progress(&format!(
            "[sven:runtime-runner] mode={kernel_mode} prompt_len={}",
            opts.prompt.len()
        ));

        // Replay any piped prior-conversation history as kernel thread context
        // before the new prompt is posted (mirrors the legacy runner's
        // `[sven:info] Loaded N prior message(s)` notice).
        let history = opts.history.clone();
        if !history.is_empty() {
            write_progress(&format!(
                "[sven:info] Loaded {} prior message(s) into conversation history",
                history.len()
            ));
        }

        // Nobody is at a headless run: its gates are answered at once, and an
        // MCP server that wants a browser sign-in is not given one. Its first
        // step waits for the MCP servers' tools, which the model may call at
        // once.
        let (events, mut events_rx) = tokio::sync::mpsc::channel(256);
        let mut options = SessionOptions::new(Arc::clone(&self.config), runtime_ctx, events);
        options.allow_interactive_oauth = false;
        options.wait_for_mcp_tools_ms = Some(sven_frontend::MCP_TOOLS_WAIT_MS);
        options.decoding = opts.decoding;
        options.journal = opts.journal_root.as_deref().and_then(|root| {
            let conversation = opts
                .output_trace
                .as_ref()
                .and_then(|p| p.file_stem())
                .map_or_else(
                    || uuid::Uuid::new_v4().to_string(),
                    |stem| stem.to_string_lossy().to_string(),
                );
            let journal = sven_frontend::journal::open_in(root, &conversation)?;
            if let Some(observe) = &opts.observe_journal {
                (observe.0)(&conversation, &journal);
            }
            Some(journal)
        });
        let spec = SessionSpec {
            machine: kernel_mode.to_string(),
            permissions: opts.agent_mode,
            model: self.config.model.clone(),
        };
        let (session, mcp_events) = SessionController::open(options, spec, history)
            .await
            .context("failed to build kernel session")?;
        crate::output::report_mcp_events(mcp_events);

        // Post the user prompt, or, for a `/goal` line, set the goal: the
        // same grammar the terminal and `sven rc` read.
        let goal_run = match goal_command(&opts.prompt, opts.goal.as_ref()) {
            Some(Ok(command)) => {
                session
                    .goal(command, true)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e} before the goal was set"))?;
                true
            }
            Some(Err(usage)) => {
                write_stderr(&format!("[sven:error] {usage}"));
                return Ok(EXIT_VALIDATION_ERROR);
            }
            None => {
                session
                    .post(opts.prompt.clone())
                    .await
                    .map_err(|e| anyhow::anyhow!("{e} before UserMessage was delivered"))?;
                false
            }
        };

        // The trajectory this run records: history replayed into the kernel
        // first, then the new prompt, so the document stands on its own.
        let mut assembler = StepAssembler::new();
        for msg in &opts.history {
            assembler.push_message(msg);
        }
        assembler.push_message(&Message::user(&opts.prompt));

        let mut state = CiOutState::new(
            opts.trace_level,
            opts.prompt.clone(),
            opts.max_tokens_budget,
            assembler,
            LedgerOutput::new(opts.token_ledger),
        );
        // What the directory held before the agent acted in it.
        state.workspace_revision = std::env::current_dir()
            .ok()
            .and_then(|dir| sven_workspace::workspace_revision(&dir))
            .map(|r| (r.head, r.dirty));

        // The step banner goes to stderr immediately; the `## User`
        // conversation section on stdout is written lazily (see
        // `ensure_user_header`) - only once the turn is about to
        // produce its first real stdout content. A turn that fails
        // before producing anything must leave stdout untouched
        // (`11_error_handling.bats`'s "produces no stdout content"),
        // and eagerly writing "## User" here (as this used to)
        // unconditionally broke that contract on every provider error.
        write_progress("[sven:step:start] 1/1");

        // `TurnExecutor` emits `UiEvent::TurnComplete` whenever a turn
        // produces neither tool calls nor an empty response - a heuristic
        // that means "hand control back" for the agent, but is a false
        // positive for verified-task: a tool-free final turn there only
        // means the model *claims* to be done, and `Attempting` reacts by
        // emitting `Effect::Verify`, not by ending the run. Treating that
        // first claim as `TurnComplete` would exit before verification (and
        // any retry) ever ran. So for this mode alone, that signal is
        // swallowed instead.
        //
        // That leaves the real question open: what *does* signal completion?
        // Not the event stream closing - the session (which this function
        // still owns at this point) keeps the kernel's observation sink alive
        // for its entire lifetime, including through the `join()` call below,
        // so the stream never ends while this function is still running:
        // waiting for it to close here would deadlock forever.
        // The kernel's status watch has no such problem - `status_rx` is an
        // independent `watch::Receiver` - so for this mode alone the loop
        // also races it and treats `RuntimeStatus.done` (set exactly when
        // `VerifiedTaskMachine::is_terminal` does) as the real end. `result`
        // from that branch is only a placeholder; the actual exit code is
        // computed from the joined `Context` after the loop (see below).
        let is_verified_task = kernel_mode == "verified-task";
        let mut status_rx = session.handle().status_watch();

        let result = loop {
            if is_verified_task && status_rx.borrow().done {
                break EXIT_SUCCESS;
            }
            let received = match deadline {
                Some(dl) => {
                    let remaining = dl.saturating_duration_since(Instant::now());
                    tokio::select! {
                        r = tokio::time::timeout(remaining, events_rx.recv()) => match r {
                            Ok(r) => r,
                            Err(_) => {
                                write_stderr(&format!(
                                    "[sven:error] RuntimeRunner timed out after {}s",
                                    (dl - started).as_secs()
                                ));
                                break EXIT_TIMEOUT;
                            }
                        },
                        _ = status_rx.wait_for(|s| s.done), if is_verified_task => {
                            break EXIT_SUCCESS;
                        }
                    }
                }
                None => {
                    tokio::select! {
                        r = events_rx.recv() => r,
                        _ = status_rx.wait_for(|s| s.done), if is_verified_task => {
                            break EXIT_SUCCESS;
                        }
                    }
                }
            };
            match received {
                Some(ev) => {
                    let suppress_turn_complete =
                        is_verified_task && matches!(ev, UiEvent::TurnComplete);
                    if let Some(done) = handle_ui_event(ev, &mut state) {
                        if !suppress_turn_complete {
                            break done;
                        }
                    }
                }
                // The session ended and dropped the sender; treat as done.
                // Close any open `## Sven` streaming section first so the
                // trailing conversation document is well-formed for a
                // downstream pipe stage (mirrors the TurnComplete / Aborted
                // finalisation paths).
                None => {
                    close_sven_section(&mut state);
                    finalise_stdout(&state.streamed_text);
                    print_total_usage(&state);
                    break if state.had_error {
                        EXIT_AGENT_ERROR
                    } else {
                        EXIT_SUCCESS
                    };
                }
            }
        };

        // What the session recorded about its calls, read before it is
        // detached or joined away.
        let call_records = CallRecords::of(&session.handle());

        // The verified-task machine's `Done`/`Parked` states are terminal
        // (unlike the agent, which idles forever awaiting the next
        // prompt), so its kernel task actually returns once the run
        // concludes and `join` is safe - it is also the only way to read the
        // verdict the machine recorded in its final `Context`, since neither
        // `RuntimeStatus` nor the UI-event stream carries facts. `result`
        // from the loop above is only a placeholder for this mode (the
        // observation stream carries no exit-code-worthy signal once
        // `TurnComplete` is suppressed - see the loop's comment); the real
        // exit code is derived from the joined context below. Every other
        // mode keeps the existing detach-and-forget behaviour and its
        // loop-derived `result` unchanged.
        // A goal run ends as its goal does: done, or why not.
        let result = if goal_run && result == EXIT_SUCCESS {
            exit_code_for_goal(state.goal.as_ref())
        } else {
            result
        };
        let (result, verdict) = if is_verified_task {
            match session.join().await {
                Ok(report) => (
                    exit_code_for_verified_task(&report.ctx),
                    verdict_from_context(&report.ctx),
                ),
                Err(e) => {
                    write_stderr(&format!(
                        "[sven:warn] verified-task kernel task did not join cleanly: {e}"
                    ));
                    (EXIT_AGENT_ERROR, None)
                }
            }
        } else {
            // Keep the runtime alive until here so the audit log flushes.
            session.detach();
            (result, None)
        };

        // A run its budget ended concludes as such, whatever error the
        // refused completion surfaced as.
        let result = super::run_budget::conclude(result);

        write_progress(&format!(
            "[sven:step:complete] 1/1 duration_ms={} tools={} success={}",
            started.elapsed().as_millis(),
            state.tools_used,
            result == EXIT_SUCCESS
        ));

        call_records.feed(&mut state.assembler);
        write_trajectory(
            state,
            result,
            &self.config,
            &opts.mode,
            verdict,
            opts.output_trace.clone(),
        );

        Ok(result)
    }
}

/// The goal command a headless prompt stands for: `None` when it is not a
/// goal run, the command's usage when it is one used wrongly (showing the
/// goal means nothing in a run that starts with none).
///
/// With `terms` the whole prompt is the objective, as given; without them a
/// `/goal` line is read, word by word, as in the terminal.
fn goal_command(
    prompt: &str,
    terms: Option<&GoalTerms>,
) -> Option<Result<sven_vocab::goal::GoalCommand, String>> {
    use sven_frontend::goal::{goal_line, verbatim_goal, GoalLine};
    if let Some(terms) = terms {
        if goal_line(prompt).is_some() {
            return Some(Err(
                "--goal-turns takes the whole prompt as the objective; \
                 a prompt that is a /goal line sets its own goal"
                    .to_string(),
            ));
        }
        return Some(verbatim_goal(prompt, terms.max_turns, terms.check.clone()));
    }
    Some(match goal_line(prompt)? {
        GoalLine::Command(command) => Ok(command),
        GoalLine::Usage(text) => Err(text),
        GoalLine::Show => Err(format!(
            "a headless run starts with no goal to show\n\n{}",
            sven_frontend::commands::builtin::goal::GOAL_USAGE
        )),
    })
}

/// How a goal run exits: 0 only when its goal completed.
fn exit_code_for_goal(goal: Option<&sven_vocab::goal::Goal>) -> i32 {
    use sven_vocab::goal::GoalStatus;
    match goal.map(|g| g.status) {
        Some(GoalStatus::Completed) => EXIT_SUCCESS,
        Some(GoalStatus::BudgetExhausted) => EXIT_BUDGET_EXHAUSTED,
        Some(GoalStatus::Blocked) => EXIT_NEEDS_HUMAN,
        Some(GoalStatus::Paused | GoalStatus::Active) | None => EXIT_STOPPED_WITHOUT_CONCLUSION,
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::goal::TurnBudget;

    #[test]
    fn runtime_runner_options_debug() {
        let opts = RuntimeRunnerOptions {
            mode: "agent".into(),
            agent_mode: AgentMode::Agent,
            prompt: "hello".into(),
            history: Vec::new(),
            project_root: None,
            timeout_secs: Some(30),
            step_timeout_secs: None,
            max_tokens_budget: None,
            append_system_prompt: None,
            no_system: false,
            no_tools: false,
            trace_level: 0,
            token_ledger: false,
            goal: None,
            output_trace: None,
            decoding: Default::default(),
            journal_root: None,
            observe_journal: None,
        };
        assert!(format!("{opts:?}").contains("agent"));
    }

    #[test]
    fn a_goal_line_sets_the_goal_and_its_end_is_the_exit_code() {
        use sven_vocab::goal::{Goal, GoalCommand, GoalStatus};
        assert!(goal_command("fix the tests", None).is_none());
        assert!(goal_command("/goalkeeper", None).is_none());
        assert!(matches!(
            goal_command("/goal --check \"cargo test\" fix the tests", None),
            Some(Ok(GoalCommand::Set { check: Some(_), .. }))
        ));
        assert!(matches!(goal_command("/goal", None), Some(Err(_))));
        assert!(matches!(goal_command("/goal check", None), Some(Err(_))));

        let terms = GoalTerms {
            max_turns: TurnBudget::Limited(4),
            check: None,
        };
        let task = "fix \"it\"\n\n  now";
        assert!(matches!(
            goal_command(task, Some(&terms)),
            Some(Ok(GoalCommand::Set { objective, max_turns: Some(TurnBudget::Limited(4)), .. })) if objective == task
        ));
        let unlimited = GoalTerms {
            max_turns: TurnBudget::Unlimited,
            check: None,
        };
        assert!(matches!(
            goal_command(task, Some(&unlimited)),
            Some(Ok(GoalCommand::Set {
                max_turns: Some(TurnBudget::Unlimited),
                ..
            }))
        ));
        assert!(matches!(
            goal_command("/goal fix it", Some(&terms)),
            Some(Err(_))
        ));

        let mut goal = Goal::new("g".into(), "x".into(), Some(3), None);
        for (status, code) in [
            (GoalStatus::Completed, EXIT_SUCCESS),
            (GoalStatus::BudgetExhausted, EXIT_BUDGET_EXHAUSTED),
            (GoalStatus::Blocked, EXIT_NEEDS_HUMAN),
            (GoalStatus::Paused, EXIT_STOPPED_WITHOUT_CONCLUSION),
        ] {
            goal.status = status;
            assert_eq!(exit_code_for_goal(Some(&goal)), code, "{status:?}");
        }
    }

    #[test]
    fn kernel_mode_maps_coding_modes_to_agent() {
        assert_eq!(RuntimeRunner::kernel_mode("code"), "agent");
        assert_eq!(RuntimeRunner::kernel_mode("plan"), "agent");
        assert_eq!(RuntimeRunner::kernel_mode("research"), "agent");
        assert_eq!(RuntimeRunner::kernel_mode("chat"), "agent");
        assert_eq!(RuntimeRunner::kernel_mode("verified-task"), "verified-task");
    }
}
