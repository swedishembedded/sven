// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `sven` CLI surface: top-level [`Cli`] args, the [`Commands`] dispatch
//! enum, and one module per subcommand group's own nested `*Commands` enum.
//!
//! This mirrors `src/run/` (see `src/main.rs`), which holds the *handler*
//! for each of these groups - this module only declares the clap grammar.
//!
//! Doc comments here are clap's `--help` text, printed verbatim, so their
//! `<NAME>` placeholders are usage syntax, not HTML; rustdoc is told so.
#![allow(rustdoc::invalid_html_tags)]

mod agent;
mod assembly;
mod auth;
mod catalog;
pub use catalog::{CatalogCommands, CatalogTarget, CommandsCommands, SkillsCommands};
mod commands;
mod config;
mod decisions;
mod disclosure;
#[cfg(feature = "document")]
mod document;
mod harness;
mod media;
mod orchestration;
mod output_format;
mod questions;
#[cfg(feature = "network")]
mod rc;
#[cfg(feature = "network")]
pub use rc::{RcAction, RcArgs};
mod profile;
mod replay;
mod task;
mod tool;

pub use assembly::ContextAssemblyArg;
pub use disclosure::DisclosureFlags;
pub use orchestration::OrchestrationArg;
pub use profile::ProfileArg;

// `AcpCommands`/`McpCommands` live in `sven-acp`/`sven-mcp` themselves,
// shared verbatim with the standalone `sven-acp`/`sven-mcp` binaries rather
// than duplicated here.
pub use agent::AgentCommands;
pub use auth::AuthCommands;
#[cfg(feature = "network")]
pub use auth::DEFAULT_SERVER;
pub use commands::{ChatsAction, Commands};
pub use config::ConfigCommands;
pub use decisions::{DecisionsCommands, DoctorCommands};
#[cfg(feature = "document")]
pub use document::{ConvertArgs, DocumentCommands, WorkerArgs};
pub use harness::{ApprovalsArg, GraphArg, HarnessCommands, HarnessRunArgs, PlanFormatArg};
pub use media::{GenerateArgs, MediaCommands};
pub use output_format::OutputFormatArg;
pub use questions::QuestionsCommands;
pub use replay::ReplayArgs;
#[cfg(feature = "network")]
pub use sven_acp::cli::AcpCommands;
#[cfg(feature = "network")]
pub use sven_mcp::cli::McpCommands;
pub use task::TaskCommands;
pub use tool::ToolCommands;

use clap::{CommandFactory, Parser};
use clap_complete::{generate, Shell};
use std::path::PathBuf;
use sven_vocab::{AgentMode, ApprovalMode};

#[derive(Parser, Debug)]
#[command(
    name = "sven",
    about = "An efficient AI coding agent for CLI and CI",
    version,
    long_about = None,
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Optional initial prompt or task description.
    /// A piped stdin is read only when there is no PROMPT (stdin is then the
    /// task) or when --stdin asks for it as additional context.
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    /// Read stdin to end and append it to PROMPT with a blank line, as one
    /// user message (`cmd | sven --stdin "fix these errors"`). Without it, a
    /// run with a PROMPT never reads or waits on stdin.
    #[arg(long)]
    pub stdin: bool,

    /// Run headless (no TUI); outputs clean text to stdout
    #[arg(long, short = 'H')]
    pub headless: bool,

    /// Run the interactive TUI even with a PROMPT: the PROMPT is sent as the
    /// first message, and the person watches the agent work on it and types
    /// further messages at any time. The session sends what a headless run
    /// of the PROMPT sends (`--append-system-prompt`, the sampling flags,
    /// `--run-timeout`'s time line); turns the person types are saved with
    /// the origin `human` in `--output-trace`. Needs a terminal.
    #[arg(long, conflicts_with_all = ["headless", "stdin", "goal_turns"])]
    pub interactive: bool,

    /// Agent mode: what the agent may do at all (research and plan never
    /// write). Default: `agent.default_mode` of the configuration, else agent.
    #[arg(long, short = 'm', value_enum)]
    pub mode: Option<AgentMode>,

    /// Whether tool calls wait for your approval.
    ///
    /// Default: `agent.approval` of the configuration. Without one, sven asks
    /// at the first start in a terminal, and a run without a person uses
    /// `auto`. `auto` runs every call the mode allows - shell and file
    /// writes included - without asking. `manual` shows you each call that is
    /// not read-only, with the tool and its command, path or arguments, and
    /// runs it only once you approve; a `task` sub-agent's and an SDLC task's
    /// calls come to the same prompt. Manual approval needs the interactive
    /// TUI: sven refuses to start it headless, or in a pipe.
    #[arg(long, value_enum)]
    pub approval: Option<ApprovalMode>,

    #[command(flatten)]
    pub disclosure: DisclosureFlags,

    #[command(flatten)]
    pub isolation: sven_frontend::isolation::IsolationFlags,

    /// A tool to remove from the session: never offered to the model, never
    /// run (adds to `tools.disabled`). Repeatable. `--disable-tool shell`
    /// runs an agent with no command execution.
    #[arg(long = "disable-tool", value_name = "NAME")]
    pub disable_tools: Vec<String>,

    /// How the context of a request is assembled from the conversation,
    /// overriding `context.assembly.mode` of the configuration file for this
    /// process.
    ///
    /// `off` sends the conversation as it is. `demote` sends the tool results of
    /// older rounds in a smaller form once the conversation outgrows its token
    /// budget; the model can expand a shortened result back to its raw text.
    /// `reconstruct` does that and starts a resumed session from a rebuilt
    /// history instead of the whole transcript.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        overrides_with = "context_assembly"
    )]
    pub context_assembly: Option<ContextAssemblyArg>,

    /// Whether the agent is offered `plan_tasks` (overrides
    /// `agent.orchestration`). `plan` lets it submit a task graph that sven
    /// validates and runs as parallel isolated sub-agents; see
    /// docs/concepts/orchestration.md.
    #[arg(long, value_enum, value_name = "MODE")]
    pub orchestration: Option<OrchestrationArg>,

    /// The run profile (overrides `agent.profile`). `compact` sends a fixed
    /// short system prompt and three compact tool definitions (`read_file`,
    /// `write_file`, `shell`) and nothing else, for a model with a small
    /// context window; the trajectory records the profile's version. See
    /// docs/guides/run-profiles.md.
    #[arg(long, value_enum, value_name = "PROFILE")]
    pub profile: Option<ProfileArg>,

    /// A deferred tool to offer in full from the first request, added after
    /// the `tools.preload` of the configuration file. Repeatable. A name no
    /// session tool has is reported once as a warning and skipped.
    #[arg(long = "preload-tool", value_name = "NAME")]
    pub preload_tools: Vec<String>,

    /// Model to use, e.g. "gpt-4o" or "anthropic/claude-opus-4-5"
    #[arg(long, short = 'M', env = "SVEN_MODEL")]
    pub model: Option<String>,

    /// Attach an image or audio file to the first user turn.
    ///
    /// Repeatable: `--attach scene.png --attach instruction.wav`.
    /// Images are sent as image content; audio is sent as audio when the model
    /// accepts it and transcribed to text otherwise.  This needs no tool call,
    /// so it also works with models that cannot call tools.
    #[arg(long = "attach", value_name = "PATH")]
    pub attach: Vec<std::path::PathBuf>,

    /// Resume a saved conversation.
    /// Supply an ID (or unique prefix / file path) to resume directly.
    /// Omit the ID to pick interactively with fzf.
    /// In headless mode an explicit ID is required.
    /// Use 'sven chats' to list available conversations.
    #[arg(long, value_name = "ID", num_args = 0..=1, default_missing_value = "")]
    pub resume: Option<String>,

    /// Start the terminal with this layout (`chat`, `work`, `review`,
    /// `oversee`, or one of `tui.windows.layouts`) instead of as it was
    /// left in this project.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["headless", "stdin"])]
    pub layout: Option<String>,

    /// Path to config file (overrides auto-discovery)
    #[arg(long, short = 'c')]
    pub config: Option<PathBuf>,

    /// Enable embedded Neovim chat view (default: plain ratatui).
    //
    // No `no-nvim` alias: clap maps an alias onto the *same* bool, so
    // `--no-nvim` switched Neovim on. It appeared in `sven completions`, so
    // users found and used it.
    #[arg(long)]
    pub nvim: bool,

    /// Accepted and does nothing: every session the command line starts is
    /// kept on this machine unless you share it (`--share`, `/share`).
    #[arg(long, conflicts_with = "share")]
    pub local: bool,

    /// Share this session (interactive or headless) with the server you
    /// signed in to, from its first entry. Without a sign-in the run is
    /// refused before it starts. Every session is local without it.
    #[arg(long)]
    pub share: bool,

    /// A label for the conversation this run records on the server
    /// (repeatable; `tui.labels` adds labels to every interactive session).
    /// Labels are a set of at most 32, each at most 48 characters.
    #[arg(long = "label", value_name = "NAME")]
    pub label: Vec<String>,

    /// Output format for headless runs (conversation | json | compact)
    #[arg(long, value_enum, default_value = "conversation")]
    pub output_format: OutputFormatArg,

    /// Directory to write run artifacts (full conversation, per-step files).
    /// Created if it does not exist.
    #[arg(long)]
    pub artifacts_dir: Option<PathBuf>,

    /// Per-step timeout in seconds (0 = no limit). Overrides config.
    #[arg(long, value_name = "SECS")]
    pub step_timeout: Option<u64>,

    /// Total run timeout in seconds (0 = no limit). Overrides config.
    #[arg(long, value_name = "SECS")]
    pub run_timeout: Option<u64>,

    /// Override the system prompt by reading from a file.
    /// The file contents are used verbatim instead of the built-in prompt.
    /// Compatible with --append-system-prompt (appended after file content).
    #[arg(long, value_name = "PATH")]
    pub system_prompt_file: Option<PathBuf>,

    /// Append text to the default system prompt (after the Guidelines section).
    /// Ignored when --system-prompt-file is given (unless both are set, in
    /// which case the text is appended after the file content).
    #[arg(long, value_name = "TEXT")]
    pub append_system_prompt: Option<String>,

    /// Compose every system prompt of the session without the context block
    /// a trajectory records as NAME (`system/append`, `system/knowledge`,
    /// ...); adds to `agent.drop_context_blocks`. With --load-trace, the run
    /// is a fork of the recorded state without that block. Repeatable.
    #[arg(long = "drop-context-block", value_name = "NAME")]
    pub drop_context_blocks: Vec<String>,

    /// Suppress Sven's built-in system prompt (identity, guidelines, project/
    /// git/CI context, skills, agents, knowledge). With no other prompt flag,
    /// the session starts with zero system tokens before the first message.
    /// Composes with --system-prompt-file / --append-system-prompt: the
    /// supplied text is still sent verbatim, just without Sven's own prompt
    /// wrapped around it.
    #[arg(long)]
    pub no_system: bool,

    /// Disable all tools for this session. No tool schemas are sent to the
    /// model (it has no way to know any tool exists) and any tool call it
    /// attempts anyway is refused. Use this to fit a small-context model
    /// that can't afford the tool schemas' token cost.
    #[arg(long)]
    pub no_tools: bool,

    /// Shorthand for --no-system --no-tools: the absolute minimal request,
    /// just the conversation messages and nothing else.
    #[arg(long)]
    pub bare: bool,

    /// Write the final agent response to a file after the run completes.
    /// The file is created (and intermediate directories) if needed.
    #[arg(long, short = 'o', value_name = "PATH")]
    pub output_last_message: Option<PathBuf>,

    /// Load conversation history from a saved ATIF trajectory file before running.
    /// The file is parsed as a full-fidelity ATIF trajectory document; the history
    /// seeds the agent and the new prompt runs on top of it.
    /// Cannot be combined with --trace.
    #[arg(long, value_name = "PATH", conflicts_with = "trace")]
    pub load_trace: Option<PathBuf>,

    /// Write the ATIF trajectory to this path after the run.
    /// If omitted, output goes to the auto-log path (.sven/logs/<timestamp>.atif.json).
    /// Cannot be combined with --trace.
    #[arg(long, value_name = "PATH", conflicts_with = "trace")]
    pub output_trace: Option<PathBuf>,

    /// Combined load + output trace: equivalent to --load-trace PATH --output-trace PATH.
    /// Loads an existing ATIF trajectory from PATH, runs, and writes back to the same file.
    /// This is the ONE session-persistence flag for both headless runs and
    /// interactive TUI launches - in TUI mode the file is kept in
    /// sync after every turn. If the file does not exist it is created
    /// automatically with a fresh session ID.
    #[arg(long, value_name = "PATH")]
    pub trace: Option<PathBuf>,

    /// Replay all tool calls recorded in the loaded trajectory with fresh
    /// results before submitting to the model.  Requires --load-trace or --trace.
    #[arg(long)]
    pub rerun_toolcalls: bool,

    /// With --rerun-toolcalls: a JSON array of `{call_id, content, is_error}`
    /// results supplied for calls of the loaded trajectory. Those calls are not
    /// run; the model reads the supplied result as the call's result, and the
    /// trajectory marks it `extra.sven.pinned`. At most 1 MiB; a pin naming a
    /// call the trajectory did not make, or one without a recorded result, is
    /// refused.
    #[arg(long, value_name = "FILE", requires = "rerun_toolcalls")]
    pub pinned_results: Option<PathBuf>,

    /// When loading a conversation with --load-trace or --trace, regenerate
    /// the system prompt from the current skills and config instead of
    /// reusing a stored one.
    ///
    /// Note: ATIF trajectories never persist the system prompt as a step -
    /// the agent always regenerates it fresh on load, so this flag currently
    /// has no additional effect on trace-loaded runs. It is kept for CLI
    /// compatibility and in case a future convention restores stored-system-
    /// prompt reuse.
    #[arg(long)]
    pub regen_system_prompt: bool,

    /// Maximum total tokens (input + output) for the entire run.
    /// When this budget is reached the runner exits with code 4.
    /// 0 or omitted means unlimited.
    ///
    /// Useful in CI pipelines where token spend must be bounded:
    ///   sven --max-tokens 50000 'review all changed files'
    #[arg(long, value_name = "TOKENS")]
    pub max_tokens: Option<u64>,

    /// Print one `[sven:ledger]` line to stderr per model request: a JSON
    /// object attributing the request's input tokens to their sources
    /// (system prompt, each tool schema, user and assistant turns, tool
    /// calls and results, media) and reconciling the estimate with the
    /// tokens the provider reported. The ledger is also saved in the
    /// trajectory; `sven ledger FILE` summarizes it.
    #[arg(long)]
    pub token_ledger: bool,

    /// Run the whole headless prompt as a standing goal with this many turns
    /// (1 to 500, or `unlimited` for no turn limit), taken verbatim as the objective: quotes, line breaks and
    /// spacing are kept, unlike a `/goal` line, which is read word by word.
    /// The run takes turns and exits as `/goal` does in a headless run (0
    /// completed, 4 out of turns, 5 blocked, 6 paused). A prompt that is
    /// itself a `/goal` line is refused. See docs/guides/goals.md.
    #[arg(long, value_name = "N|unlimited", value_parser = parse_goal_turns)]
    pub goal_turns: Option<sven_vocab::goal::TurnBudget>,

    /// The command that decides whether the `--goal-turns` goal is done: run
    /// in the project after each turn, it passes on exit status 0 (within 600
    /// seconds). Given as one command line, quoted as `/goal --check` takes
    /// it. Needs `--goal-turns`.
    #[arg(long, value_name = "COMMAND", requires = "goal_turns")]
    pub goal_check: Option<String>,

    /// Sample every model request of a headless run at this temperature
    /// (0.0 to 2.0), overriding `model.temperature`. Sub-agents the run
    /// starts sample the same way.
    #[arg(long, value_name = "T")]
    pub temperature: Option<f64>,

    /// Nucleus-sampling mass (above 0.0, at most 1.0) of every model request
    /// of a headless run.
    #[arg(long, value_name = "P")]
    pub top_p: Option<f64>,

    /// Keep only the K most probable tokens (K at least 1) when sampling
    /// every model request of a headless run.
    #[arg(long, value_name = "K")]
    pub top_k: Option<u32>,

    /// Seed every model request of a headless run. A control the provider
    /// does not honour is refused before anything is sent, unless
    /// `model.sampling_best_effort` allows it; the trajectory records the
    /// controls that took effect (`extra.sven.sampling_honoured`).
    #[arg(long, value_name = "N")]
    pub seed: Option<u64>,

    /// Ask the model for the sampled token ids and their log-probabilities
    /// (a brain server's `policy_trace`), recorded in each step's metrics.
    #[arg(long)]
    pub logprobs: bool,

    /// With `--logprobs` (implied): also record the K most probable token
    /// ids and their log-probabilities at every generated position (a brain
    /// server's `policy_trace` `top_log_probs`). A server that cannot return
    /// them fails the run, naming the field; K is at least 1.
    #[arg(long, value_name = "K")]
    pub top_logprobs: Option<u32>,

    /// With `--logprobs` (implied): also record the set the sampler drew each
    /// token from (the survivors of its top-k / top-p / min-p cut, at most N
    /// ids per position, N in 1..=256) and the log-probability of each token
    /// under it (a brain server's `policy_trace` `support`). A server that
    /// cannot return them fails the run, naming the field.
    #[arg(long, value_name = "N")]
    pub sampler_support: Option<u32>,

    /// Append every model request this process sends, exactly as sent, and
    /// what came back to FILE (JSONL). `sven replay FILE` sends one again.
    #[arg(long, value_name = "FILE")]
    pub record_requests: Option<PathBuf>,

    /// Serve this headless run's control protocol on a Unix socket at PATH
    /// (created 0600, for this user only), so a person can follow it and
    /// send it messages with `sven attach PATH`. The run is the socket's one
    /// session; the socket goes away when the run ends.
    #[arg(long, value_name = "PATH", conflicts_with = "interactive")]
    pub control_socket: Option<PathBuf>,

    /// Increase verbosity (-v = debug, -vv = trace)
    #[arg(long, short = 'v', action = clap::ArgAction::Count)]
    pub verbose: u8,
}

impl Cli {
    /// Returns true only when the run explicitly asks for headless: the
    /// `--headless` flag, or `--stdin`, which asks for extra input on top
    /// of the PROMPT and so always runs as one user message. A PROMPT alone
    /// does not make a run headless - in a terminal it opens the TUI with
    /// the PROMPT as its first message - and neither does piped stdin or
    /// stdout; those decide whether stdin is read (`Cli::reads_stdin`),
    /// never how the session runs.
    ///
    /// Piped I/O therefore no longer forces headless mode. Start sven that
    /// way with `--headless` (`echo "task" | sven --headless`,
    /// `sven "task" | sven --headless --stdin "follow-up"`); an interactive
    /// session behind a pipe would write escape codes into the pipe.
    pub fn is_headless(&self) -> bool {
        self.headless || self.stdin
    }

    /// Refuses `--interactive` where no person can watch: a subcommand, or
    /// standard input or output that is not a terminal (the TUI would write
    /// escape codes into the pipe). A run without `--interactive` may pass
    /// either way: a PROMPT opens the TUI when there is a terminal and runs
    /// unattended when asked (`--headless`, `--stdin`).
    pub fn check_interactive(&self) -> Result<(), String> {
        if !self.interactive {
            return Ok(());
        }
        if self.command.is_some() {
            return Err("--interactive runs the TUI; a subcommand runs none".to_string());
        }
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return Err(
                "--interactive needs a terminal on standard input and output; \
                 run it in a terminal, or ask for headless with --headless"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Refuses `--approval manual` anywhere but the interactive TUI: nobody
    /// could answer the prompts, and approving on their behalf is exactly
    /// what manual approval rules out. Checked before anything runs.
    pub fn check_approval(&self) -> anyhow::Result<()> {
        if self.approval != Some(ApprovalMode::Manual) {
            return Ok(());
        }
        let not_interactive = if self.command.is_some() {
            Some("a subcommand runs no interactive session")
        } else if self.is_headless() {
            Some("this run is headless (--headless, or stdin/stdout not a terminal)")
        } else {
            None
        };
        match not_interactive {
            Some(why) => anyhow::bail!(
                "--approval manual needs the interactive TUI on a terminal, and {why}; \
                 run `sven` in a terminal, or drop --approval manual"
            ),
            None => Ok(()),
        }
    }

    /// The goal terms `--goal-turns` and `--goal-check` give an unattended
    /// prompt run: a headless or `--interactive` run with a PROMPT or a
    /// piped task, or `None` without `--goal-turns`.
    ///
    /// # Errors
    /// When the run is neither headless nor `--interactive`, or the check
    /// holds no command: refused before anything runs.
    pub fn goal_terms(&self) -> Result<Option<sven_ci::GoalTerms>, String> {
        let Some(max_turns) = self.goal_turns else {
            return Ok(None);
        };
        if self.command.is_some() || !(self.is_headless() || self.interactive) {
            return Err("--goal-turns sets the goal of a headless run: \
                 give a PROMPT or pipe one in, with --headless"
                .to_string());
        }
        let check = self
            .goal_check
            .as_deref()
            .map(sven_frontend::goal::check_from_line)
            .transpose()
            .map_err(|why| format!("--goal-check: {why}"))?;
        Ok(Some(sven_ci::GoalTerms { max_turns, check }))
    }

    /// How a headless run samples its requests and whether it asks for the
    /// sampled tokens (`--temperature`, `--top-p`, `--top-k`, `--seed`,
    /// `--logprobs`); the default sets nothing.
    ///
    /// # Errors
    /// A value out of range, or a sampling flag on a run that is not a
    /// headless prompt run: refused before anything runs.
    pub fn decoding(&self) -> Result<sven_frontend::Decoding, String> {
        let sampling = sven_model::SamplingParams {
            temperature: self.temperature,
            top_p: self.top_p,
            top_k: self.top_k,
            seed: self.seed,
        };
        let decoding = sven_frontend::Decoding {
            sampling,
            want_logprobs: self.logprobs
                || self.top_logprobs.is_some()
                || self.sampler_support.is_some(),
            top_logprobs: self.top_logprobs,
            sampler_support: self.sampler_support,
        };
        if decoding == sven_frontend::Decoding::default() {
            return Ok(decoding);
        }
        if self.command.is_some() || !(self.is_headless() || self.interactive) {
            return Err(
                "--temperature, --top-p, --top-k, --seed, --logprobs, --top-logprobs and --sampler-support set how a \
                 headless or --interactive run samples: give a PROMPT or pipe one in"
                    .to_string(),
            );
        }
        if let Some(t) = self.temperature.filter(|t| !(0.0..=2.0).contains(t)) {
            return Err(format!("--temperature {t}: must be from 0.0 to 2.0"));
        }
        if let Some(p) = self.top_p.filter(|p| !(*p > 0.0 && *p <= 1.0)) {
            return Err(format!("--top-p {p}: must be above 0.0 and at most 1.0"));
        }
        if self.top_k == Some(0) {
            return Err("--top-k 0: must be at least 1".to_string());
        }
        if self.top_logprobs == Some(0) {
            return Err("--top-logprobs 0: must be at least 1".to_string());
        }
        if let Some(n) = self.sampler_support {
            sven_vocab::SamplerSupport::check_size(n)
                .map_err(|e| format!("--sampler-support: {e}"))?;
        }
        Ok(decoding)
    }

    /// Whether a headless run reads stdin: when --stdin asks for it, or when
    /// there is no PROMPT and stdin is not a terminal, so stdin is the task.
    /// Deciding from the arguments alone means an inherited pipe that nobody
    /// writes to or closes can never stall a run that already has its task.
    pub fn reads_stdin(&self) -> bool {
        self.stdin || (self.prompt.is_none() && !std::io::stdin().is_terminal())
    }

    /// The mode of this run: `--mode` when given, else the configured
    /// `agent.default_mode`.
    pub fn agent_mode(&self, configured_default: AgentMode) -> AgentMode {
        self.mode.unwrap_or(configured_default)
    }

    /// Resolve the effective trace input path: --load-trace takes priority, then --trace.
    ///
    /// `--trace` on a missing file starts a fresh session there, but
    /// `--load-trace` only reads: a missing file is an error rather than a
    /// silent fresh start, which would run the task without its history.
    pub fn effective_load_trace(&self) -> anyhow::Result<Option<&PathBuf>> {
        if let Some(path) = &self.load_trace {
            anyhow::ensure!(
                path.exists(),
                "--load-trace {}: no such file",
                path.display()
            );
        }
        Ok(self.load_trace.as_ref().or(self.trace.as_ref()))
    }

    /// Resolve the effective trace output path: --output-trace takes priority, then --trace.
    pub fn effective_output_trace(&self) -> Option<&PathBuf> {
        self.output_trace.as_ref().or(self.trace.as_ref())
    }
}

/// `--goal-turns`: a number from 1 to 500, or `unlimited` in any case.
fn parse_goal_turns(text: &str) -> Result<sven_vocab::goal::TurnBudget, String> {
    use sven_vocab::goal::{TurnBudget, MAX_TURNS_LIMIT};
    match text.parse::<TurnBudget>()? {
        TurnBudget::Limited(n) if n > MAX_TURNS_LIMIT => Err(format!(
            "{n} is more than {MAX_TURNS_LIMIT} turns; use unlimited for no limit"
        )),
        budget => Ok(budget),
    }
}

pub fn print_completions(shell: Shell) {
    let mut cmd = Cli::command();
    generate(shell, &mut cmd, "sven", &mut std::io::stdout());
}

// TTY detection re-uses the stdlib IsTerminal trait (stable since Rust 1.70).
// Import it into scope so callers can call .is_terminal() on Stdin/Stdout.
use std::io::IsTerminal as _;

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied()))
            .expect("the arguments parse")
    }

    /// `sven rc` offers terminals to the person's browser unless told not
    /// to; `--terminal`, which older command lines pass, still parses.
    /// `chat` and `sdlc` are no longer modes: the refusal names what is left.
    #[test]
    fn a_removed_mode_is_refused_naming_the_remaining_ones() {
        for removed in ["chat", "sdlc"] {
            let error = Cli::try_parse_from(["sven", "--mode", removed, "x"])
                .expect_err(removed)
                .to_string();
            for kept in ["research", "plan", "agent"] {
                assert!(error.contains(kept), "{removed}: {error}");
            }
        }
        assert!(Cli::try_parse_from(["sven", "--mode", "research", "x"]).is_ok());
    }

    /// `sven rc` exists only with the `network` feature.
    #[cfg(feature = "network")]
    #[test]
    fn rc_offers_terminals_unless_told_not_to() {
        for (args, expected) in [
            (&["rc"][..], true),
            (&["rc", "--terminal"], true),
            (&["rc", "--no-terminal"], false),
        ] {
            let Some(Commands::Rc(rc)) = cli(args).command else {
                panic!("{args:?} is sven rc");
            };
            assert_eq!(rc.offers_terminals(), expected, "{args:?}");
        }
        assert!(
            Cli::try_parse_from(["sven", "rc", "--terminal", "--no-terminal"]).is_err(),
            "both at once is refused"
        );
    }

    /// `sven auth login` signs in to the hosted sven service unless told
    /// another server.
    #[cfg(feature = "network")]
    #[test]
    fn auth_login_defaults_to_the_hosted_service() {
        for (args, expected) in [
            (&["auth", "login"][..], "https://sven.swedishembedded.com"),
            (
                &["auth", "login", "--server", "localhost:3000"],
                "localhost:3000",
            ),
        ] {
            let Some(Commands::Auth {
                command: AuthCommands::Login { server, .. },
            }) = cli(args).command
            else {
                panic!("{args:?} is not `auth login`");
            };
            assert_eq!(server, expected);
        }
    }

    #[cfg(feature = "network")]
    #[test]
    fn auth_login_no_browser_is_opt_in() {
        for (args, expected) in [
            (&["auth", "login"][..], false),
            (&["auth", "login", "--no-browser"], true),
        ] {
            let Some(Commands::Auth {
                command: AuthCommands::Login { no_browser, .. },
            }) = cli(args).command
            else {
                panic!("{args:?} is not `auth login`");
            };
            assert_eq!(no_browser, expected);
        }
    }

    #[cfg(feature = "network")]
    #[test]
    fn auth_login_json_is_opt_in() {
        for (args, expected) in [
            (&["auth", "login"][..], false),
            (&["auth", "login", "--json", "--no-browser"], true),
        ] {
            let Some(Commands::Auth {
                command: AuthCommands::Login { json, .. },
            }) = cli(args).command
            else {
                panic!("{args:?} is not `auth login`");
            };
            assert_eq!(json, expected);
        }
    }

    /// A start-credential host is an ordinary `sven rc`, never a hosted one.
    #[cfg(feature = "network")]
    #[test]
    fn rc_login_file_conflicts_with_hosted() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied()))
        };
        assert!(parse(&["rc", "--login-file", "/run/login.yaml"]).is_ok());
        for hosted in [
            &["--hosted", "--sandbox", "/srv/x"][..],
            &["--hosted", "--container"],
        ] {
            let mut args = vec!["rc", "--login-file", "/run/login.yaml"];
            args.extend_from_slice(hosted);
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    /// An explicit `--mode` wins; without one the configured default applies.
    #[test]
    fn mode_falls_back_to_the_configured_default() {
        assert_eq!(
            cli(&["fix it"]).agent_mode(AgentMode::Plan),
            AgentMode::Plan
        );
        assert_eq!(
            cli(&["--mode", "research", "fix it"]).agent_mode(AgentMode::Plan),
            AgentMode::Research
        );
        assert_eq!(
            cli(&["-m", "agent", "fix it"]).agent_mode(AgentMode::Plan),
            AgentMode::Agent
        );
    }

    /// Manual approval with nobody at a terminal to answer is refused before
    /// anything runs, never left to hang at the first prompt.
    #[test]
    fn manual_approval_is_refused_where_nobody_can_answer() {
        for args in [
            &["--approval", "manual", "--headless", "fix it"][..],
            // --stdin asks for extra input on top of the PROMPT: unattended.
            &["--approval", "manual", "--stdin", "fix it"],
            &["--approval", "manual", "chats"],
            // A bare PROMPT is no longer refused here: it opens the TUI,
            // where manual approval works; the terminal check covers pipes.
        ] {
            let err = cli(args).check_approval().expect_err("refused");
            assert!(
                err.to_string()
                    .contains("--approval manual needs the interactive TUI"),
                "{args:?}: {err}"
            );
        }
    }

    #[test]
    fn the_run_profile_is_chosen_with_a_flag_and_otherwise_left_to_configuration() {
        assert_eq!(cli(&["fix it"]).profile, None);
        assert_eq!(
            cli(&["--profile", "compact", "fix it"]).profile,
            Some(ProfileArg::Compact)
        );
        assert!(Cli::try_parse_from(["sven", "--profile", "tiny", "x"]).is_err());
    }

    #[test]
    fn orchestration_is_chosen_with_a_flag_and_otherwise_left_to_configuration() {
        assert_eq!(cli(&["fix it"]).orchestration, None);
        assert_eq!(
            cli(&["--orchestration", "plan", "fix it"]).orchestration,
            Some(OrchestrationArg::Plan)
        );
        assert!(Cli::try_parse_from(["sven", "--orchestration", "swarm", "x"]).is_err());
    }

    #[test]
    fn goal_flags_give_a_headless_run_its_goal_terms() {
        assert!(cli(&["--headless", "fix it"])
            .goal_terms()
            .unwrap()
            .is_none());
        // The terms come from the unattended prompt run: --headless with a
        // PROMPT. A bare PROMPT is interactive and not accepted; neither is
        // a headless run without one.
        let terms = cli(&[
            "--headless",
            "--goal-turns",
            "9",
            "--goal-check",
            "make test",
            "fix it",
        ])
        .goal_terms()
        .unwrap()
        .expect("terms");
        assert_eq!(terms.max_turns, sven_vocab::goal::TurnBudget::Limited(9));
        assert_eq!(terms.check.unwrap().argv, ["make", "test"]);
        for word in ["unlimited", "Unlimited"] {
            let terms = cli(&["--headless", "--goal-turns", word, "fix it"])
                .goal_terms()
                .unwrap()
                .expect("terms");
            assert_eq!(terms.max_turns, sven_vocab::goal::TurnBudget::Unlimited);
        }
        // Refused before anything runs: out of range, a check without turns,
        // a blank check, or a run with no objective.
        for args in [
            &["--headless", "--goal-turns", "0", "fix it"][..],
            &["--headless", "--goal-turns", "501", "fix it"],
            &["--headless", "--goal-turns", "x", "fix it"],
            &["--headless", "--goal-check", "make test", "fix it"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied())).is_err(),
                "{args:?}"
            );
        }
        assert!(cli(&[
            "--headless",
            "--goal-turns",
            "3",
            "--goal-check",
            " ",
            "fix it"
        ])
        .goal_terms()
        .is_err());
        // --goal-turns now needs an unattended prompt run: --headless (or
        // --interactive); the task comes from the PROMPT or piped stdin. A
        // bare PROMPT stays interactive and is refused.
        assert!(cli(&["--goal-turns", "3", "fix it"]).goal_terms().is_err());
        assert!(
            cli(&["--headless", "--goal-turns", "3"])
                .goal_terms()
                .unwrap()
                .is_some(),
            "a piped task is an objective"
        );
        assert!(cli(&["--goal-turns", "3", "--headless", "chats"])
            .goal_terms()
            .is_err());
    }

    #[test]
    fn sampling_flags_give_a_headless_run_its_decoding() {
        let none = cli(&["fix it"]).decoding().unwrap();
        assert_eq!(none, sven_frontend::Decoding::default());
        let set = cli(&[
            "--temperature",
            "0.7",
            "--headless",
            "--top-p",
            "0.9",
            "--top-k",
            "20",
            "--seed",
            "41",
            "--top-logprobs",
            "5",
            "--sampler-support",
            "64",
            "fix it",
        ])
        .decoding()
        .unwrap();
        assert_eq!(set.top_logprobs, Some(5));
        assert_eq!(set.sampler_support, Some(64));
        assert_eq!(set.sampling.temperature, Some(0.7));
        assert_eq!(set.sampling.top_p, Some(0.9));
        assert_eq!(set.sampling.top_k, Some(20));
        assert_eq!(set.sampling.seed, Some(41));
        assert!(set.want_logprobs);
        // Refused before anything runs: out of range (an interactive run with
        // a PROMPT is accepted, as the set above shows), or a run that is
        // neither headless nor --interactive.
        for args in [
            &["--headless", "--temperature", "-0.1", "fix it"][..],
            &["--headless", "--top-p", "0", "fix it"],
            &["--headless", "--top-p", "1.5", "fix it"],
            &["--headless", "--top-k", "0", "fix it"],
            &["--headless", "--seed", "-1", "fix it"],
            &["--headless", "--top-logprobs", "0", "fix it"],
            &["--headless", "--sampler-support", "0", "fix it"],
            &["--headless", "--sampler-support", "257", "fix it"],
        ] {
            let parsed = Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied()));
            assert!(parsed.map_or(true, |c| c.decoding().is_err()), "{args:?}");
        }
        assert!(cli(&["--seed", "3", "chats"]).decoding().is_err());
    }

    #[test]
    fn headless_runs_only_when_explicitly_asked_for() {
        let run = cli(&["--interactive", "--temperature", "0.6", "fix it"]);
        assert!(!run.is_headless());
        assert_eq!(run.decoding().unwrap().sampling.temperature, Some(0.6));
        // Tests run without a terminal: refused before anything starts.
        assert!(run.check_interactive().is_err());
        assert!(cli(&["fix it"]).check_interactive().is_ok());
        // A bare PROMPT does not make a run headless, even where there is
        // no terminal (tests): it opens the TUI with the PROMPT as its
        // first message. Only --headless and --stdin ask for one.
        let prompt_only = cli(&["fix it"]);
        assert!(
            !prompt_only.is_headless(),
            "a PROMPT alone stays interactive"
        );
        assert!(
            prompt_only.decoding().is_ok(),
            "a prompt run samples as asked"
        );
        // Piped I/O never decides either: it decides whether stdin is read.
        assert!(!cli(&[]).is_headless());
        // The explicit requests:
        assert!(cli(&["--stdin", "fix it"]).is_headless());
        assert!(cli(&["--headless", "fix it"]).is_headless());
        for args in [
            &["--interactive", "--headless", "fix it"][..],
            &["--interactive", "--stdin", "fix it"],
            &["--interactive", "--goal-turns", "3", "fix it"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("sven").chain(args.iter().copied())).is_err(),
                "{args:?}"
            );
        }
    }

    #[test]
    fn auto_approval_runs_anywhere_and_an_unsaid_one_is_told_apart() {
        assert_eq!(cli(&["fix it"]).approval, None);
        assert!(cli(&["--headless", "fix it"]).check_approval().is_ok());
        for args in [
            &["--headless", "fix it"][..],
            &["--approval", "auto", "chats"],
        ] {
            assert!(cli(args).check_approval().is_ok(), "{args:?}");
        }
    }
}
