// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use std::io::{self, Read};
use std::sync::Arc;

use anyhow::Context;

use crate::cli::{Cli, OutputFormatArg};
use sven_ci::{find_project_root, CiOptions, CiRunner, OutputFormat};
use sven_vocab::AgentMode;

/// How long stdin may stay silent before the wait is announced. Long enough
/// that an ordinary pipe never prints it, short enough that a stuck run is
/// explained before anyone concludes sven has hung.
const STDIN_NOTICE_DELAY_MS: u64 = 2_000;

/// Read stdin to end, announcing the wait if it does not finish promptly.
///
/// Only reached when stdin is input by contract ([`Cli::reads_stdin`]), so a
/// slow producer is waited for. After a short grace period the wait is
/// announced on stderr, so a stuck run explains itself instead of appearing
/// hung.
fn read_stdin_to_end() -> anyhow::Result<String> {
    use std::sync::mpsc;

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = String::new();
        let result = io::stdin().read_to_string(&mut buf).map(|_| buf);
        let _ = tx.send(result);
    });

    let waited = rx.recv_timeout(std::time::Duration::from_millis(STDIN_NOTICE_DELAY_MS));
    let result = match waited {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            eprintln!(
                "[sven:info] waiting for stdin: it is the task input, but nothing has arrived yet. \
                 Pass the task as a PROMPT argument if stdin is not meant to be read."
            );
            rx.recv().context("reading stdin")?
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            anyhow::bail!("stdin reader stopped unexpectedly")
        }
    };
    result.context("reading stdin")
}

pub(crate) async fn run_ci(
    mut cli: Cli,
    config: Arc<sven_bootstrap::Config>,
) -> anyhow::Result<()> {
    // ── Detect project root ──────────────────────────────────────────────────
    let project_root = find_project_root().ok();
    // Checked in `run_cli` before anything ran; read again for the runner.
    let goal = cli.goal_terms().map_err(anyhow::Error::msg)?;
    let decoding = cli.decoding().map_err(anyhow::Error::msg)?;
    #[cfg(feature = "network")]
    let recordings = headless_recordings(cli.share, cli.label.clone())?;
    #[cfg(feature = "network")]
    let observe_journal = recordings
        .as_ref()
        .map(super::recording::SessionRecordings::observer);
    #[cfg(not(feature = "network"))]
    let observe_journal = {
        anyhow::ensure!(
            !cli.share,
            "this sven was built without the network, so it cannot record a run"
        );
        None
    };
    // `--mode`, else `SVEN_MODE`, else the configured default: the one mode
    // the run's tools are held to, whichever runner takes it.
    let mode = match mode_from_env(std::env::var("SVEN_MODE").ok())? {
        Some(from_env) => cli.mode.unwrap_or(from_env),
        None => cli.agent_mode(config.agent.default_mode),
    };

    // ── --resume in headless mode ────────────────────────────────────────────
    // Maps onto the same semantics as an explicit `--trace PATH`: the
    // resolved session file becomes both the load source and the
    // write-back target, so a headless resume appends to the same session
    // rather than forking a new one under an auto-log path. `--load-trace`
    // alone does NOT imply write-back (see `CiOptions::load_trace`'s doc
    // comment), so `--resume` must map onto `--trace`, never `--load-trace`.
    if let Some(id) = &cli.resume {
        if id.is_empty() {
            anyhow::bail!(
                "--resume requires an explicit ID in headless mode.\n\
                 Use 'sven chats' to list available sessions."
            );
        }
        let path = sven_session_store::resolve_session_id(id)
            .with_context(|| format!("resolving session id '{id}'"))?;
        cli.trace = Some(path);
    }

    // ── Resolve effective trace I/O paths ─────────────────────────────────────
    let load_trace = cli.effective_load_trace()?.cloned();
    let output_trace = cli.effective_output_trace().cloned();

    // ── Read input ───────────────────────────────────────────────────────────
    // Stdin is read only when it is input by contract (`Cli::reads_stdin`);
    // with --stdin and a positional prompt (e.g.
    // `cmd | sven --stdin "fix these errors"`), stdin is appended to the prompt
    // with a blank line and passed as the single user message. The positional
    // prompt stays separate so the runner can use it as the new task when stdin
    // is a piped conversation (e.g. `sven 'plan' | sven --stdin 'summarize'`).
    let input = if cli.reads_stdin() {
        read_stdin_to_end()?
    } else {
        String::new()
    };
    let extra_prompt = cli.prompt.clone();

    // ── HSM kernel path ───────────────────────────────────────────────────────
    // Every headless run is driven by the HSM kernel. There are two kernel-backed
    // entry points and the routing below picks between them:
    //
    //   * `RuntimeRunner` - the reactive-agent single-turn path: it drives one
    //     turn to completion and streams a conversation document. It handles a
    //     fresh single prompt *and* a piped prior-conversation document replayed
    //     as history (`sven '…' | sven --stdin 'next task'`).
    //   * `CiRunner` - the full runner, also kernel-backed (it runs every
    //     turn on the kernel via `KernelAgent`). It owns the features that
    //     `RuntimeRunner` does not: JSONL, `--artifacts-dir`,
    //     `--output-format json/compact`, `--output-last-message`,
    //     `--system-prompt-file`, `--attach`, `--control-socket`, trace load/save.
    //
    // A run that uses any of those features falls through to `CiRunner`
    // to preserve them; everything else takes the `RuntimeRunner` path.

    // Piped stdin that itself looks like a prior sven conversation document is
    // replayed as history (parsed into prior messages + a trailing pending
    // turn), not concatenated into a single prompt.
    let input_is_conversation = input.lines().any(|line| {
        matches!(
            line.trim_end(),
            "## User" | "## Sven" | "## Tool" | "## Tool Result"
        )
    });

    // The kernel `RuntimeRunner` drives one reactive-agent turn to completion.
    // It handles both a fresh single prompt *and* a piped prior-conversation
    // document replayed as history (`sven '…' | sven --stdin 'next task'`). The
    // features listed above live in `CiRunner`; a run using any of them falls
    // through to preserve those features.
    let runtime_runner_features_only = matches!(cli.output_format, OutputFormatArg::Conversation)
        && cli.artifacts_dir.is_none()
        && cli.output_last_message.is_none()
        && cli.system_prompt_file.is_none()
        // `--attach` is loaded into the first user turn by `CiRunner` alone
        // (`RunOptions::attachments`); `RuntimeRunner` has no attachment path
        // at all, so routing an attach run to it silently dropped the flag and
        // the model received a bare prompt. Treat it like every other feature
        // only `CiRunner` implements.
        && cli.attach.is_empty()
        // JSONL steps and a JSON trajectory are history only the full runner
        // reads; the single-prompt runner would hand them to the model as text.
        && !sven_ci::is_trace_input(&input)
        // A person's messages to the run are taken between steps and
        // recorded by the full runner alone.
        && cli.control_socket.is_none()
        // A goal run writes its trajectory itself (`RuntimeRunnerOptions::output_trace`).
        && (cli.effective_output_trace().is_none() || goal.is_some());

    let runs_on_runtime_runner = load_trace.is_none() && runtime_runner_features_only;
    if goal.is_some() && !runs_on_runtime_runner {
        // The full runner has no goal run: refuse rather than run the
        // prompt as a plain message and ignore the goal.
        return Err(super::UsageError(
            "--goal-turns runs a single prompt as a goal; it cannot be combined \
             with --artifacts-dir, --attach, --output-format, \
             --output-last-message, --system-prompt-file, --control-socket, a loaded trace, \
             or piped trace input"
                .into(),
        )
        .into());
    }
    if runs_on_runtime_runner {
        // Resolve the new prompt and any prior history to replay.
        //
        // When stdin is a prior sven conversation document, parse it into
        // history + a trailing pending user turn. The new task is the CLI
        // positional prompt (if any), else the pending turn. History is seeded
        // into the kernel thread so the turn sees full context. Otherwise stdin
        // is plain text: trim it (notably the trailing newline piped stdin
        // always carries so exact-match model routing sees `"ping"`, not
        // `"ping\n"`) and merge with any positional prompt.
        let (prompt, history) = if input_is_conversation {
            match sven_session_store::parse_conversation(&input) {
                Ok(conv) => {
                    let new_task = extra_prompt
                        .as_ref()
                        .map(|p| p.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or(conv.pending_user_input);
                    match new_task {
                        Some(task) => (task, conv.history),
                        None => {
                            return Err(super::UsageError(
                                "Piped conversation has no pending task.\n\
                                 \n\
                                 To continue a piped conversation provide a prompt:\n\
                                 \n\
                                 \tsven 'task1' | sven --stdin 'task2'\n\
                                 \n\
                                 Or end the piped output with an unanswered ## User section\n\
                                 so the next sven instance picks it up automatically."
                                    .into(),
                            )
                            .into());
                        }
                    }
                }
                // If the document fails to parse, fall back to treating stdin as
                // a plain single prompt rather than losing the run.
                Err(e) => {
                    eprintln!(
                        "[sven:warn] Failed to parse piped input as conversation ({e}), \
                         treating as plain prompt"
                    );
                    let prompt = match &extra_prompt {
                        Some(p) if !input.trim().is_empty() => {
                            format!("{}\n\n{}", input.trim(), p.trim())
                        }
                        Some(p) => p.trim().to_string(),
                        None => input.trim().to_string(),
                    };
                    (prompt, Vec::new())
                }
            }
        } else {
            let prompt = match &extra_prompt {
                Some(p) if !input.trim().is_empty() => {
                    format!("{}\n\n{}", input.trim(), p.trim())
                }
                Some(p) => p.trim().to_string(),
                None => input.trim().to_string(),
            };
            (prompt, Vec::new())
        };
        // Apply the `--model` override into the config the kernel builds from
        // (the legacy CiRunner does the same before constructing its agent).
        let kernel_config = if let Some(m) = &cli.model {
            let mut cfg = (*config).clone();
            cfg.model = cfg.resolve_model(m);
            Arc::new(cfg)
        } else {
            config.clone()
        };
        let runner = sven_ci::RuntimeRunner::new(kernel_config);
        let code = runner
            .run(sven_ci::RuntimeRunnerOptions {
                mode: AgentMode::Agent.to_string(),
                agent_mode: mode,
                prompt,
                history,
                project_root: project_root.clone(),
                timeout_secs: cli.run_timeout,
                step_timeout_secs: cli.step_timeout,
                max_tokens_budget: cli.max_tokens,
                append_system_prompt: cli.append_system_prompt.clone(),
                no_system: cli.no_system || cli.bare,
                no_tools: cli.no_tools || cli.bare,
                trace_level: cli.verbose,
                token_ledger: cli.token_ledger,
                goal,
                output_trace: cli.effective_output_trace().cloned(),
                decoding,
                journal_root: Some(sven_session_store::journal_dir()),
                observe_journal,
            })
            .await;
        #[cfg(feature = "network")]
        if let Some(recordings) = recordings {
            recordings.finish().await;
        }
        super::exit_after_run(code);
    }

    // ── Map CLI output format ─────────────────────────────────────────────────
    let output_format = match cli.output_format {
        OutputFormatArg::Conversation => OutputFormat::Conversation,
        OutputFormatArg::Json => OutputFormat::Json,
        OutputFormatArg::Compact => OutputFormat::Compact,
        OutputFormatArg::Jsonl => OutputFormat::Jsonl,
    };

    let opts = CiOptions {
        mode,
        model_override: cli.model,
        input,
        extra_prompt,
        project_root,
        output_format,
        artifacts_dir: cli.artifacts_dir,
        step_timeout_secs: cli.step_timeout,
        run_timeout_secs: cli.run_timeout,
        output_last_message: cli.output_last_message,
        system_prompt_file: cli.system_prompt_file,
        append_system_prompt: cli.append_system_prompt,
        no_system: cli.no_system || cli.bare,
        no_tools: cli.no_tools || cli.bare,
        trace_level: cli.verbose,
        load_trace,
        output_trace,
        rerun_toolcalls: cli.rerun_toolcalls,
        pinned_results: cli.pinned_results,
        regen_system_prompt: cli.regen_system_prompt,
        max_tokens_budget: cli.max_tokens,
        attachments: cli.attach,
        token_ledger: cli.token_ledger,
        decoding,
        control_socket: cli.control_socket,
        journal_root: Some(sven_session_store::journal_dir()),
        observe_journal,
    };

    let result = CiRunner::new(config).run(opts).await;
    #[cfg(feature = "network")]
    if let Some(recordings) = recordings {
        recordings.finish().await;
    }
    result
}

#[cfg(feature = "network")]
/// A headless run is recorded only when it asks (`--share`, SL-SPEC-004
/// D-10), and then only with a sign-in: asked for without one, it is
/// refused before anything runs.
fn headless_recordings(
    share: bool,
    labels: Vec<String>,
) -> anyhow::Result<Option<super::recording::SessionRecordings>> {
    if !share {
        return Ok(None);
    }
    let login = sven_remote::login::load()?
        .ok_or_else(|| anyhow::anyhow!("--share records the run on the server you signed in to; run `sven auth login --server URL` first"))?;
    let directory = std::env::current_dir().and_then(|d| d.canonicalize())?;
    Ok(Some(super::recording::SessionRecordings::new(
        login,
        "headless",
        labels,
        directory,
        sven_session_store::journal_dir(),
        true,
    )))
}

/// The mode `SVEN_MODE` names, when it is set (an empty variable is how a
/// pipeline template says "not set"): one of the modes `--mode` takes, or a
/// refusal naming them.
fn mode_from_env(value: Option<String>) -> anyhow::Result<Option<AgentMode>> {
    value
        .filter(|name| !name.is_empty())
        .map(|name| {
            AgentMode::parse(&name)
                .map_err(|refusal| super::UsageError(format!("SVEN_MODE: {refusal}")).into())
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_names_one_of_the_modes_or_none() {
        assert_eq!(mode_from_env(None).unwrap(), None);
        assert_eq!(mode_from_env(Some(String::new())).unwrap(), None);
        for mode in AgentMode::ALL {
            assert_eq!(mode_from_env(Some(mode.to_string())).unwrap(), Some(mode));
        }
    }

    #[test]
    fn a_word_that_is_not_a_mode_is_refused_naming_the_modes() {
        for word in ["chat", "sdlc", "verified-task", "Agent"] {
            let refusal = mode_from_env(Some(word.into())).unwrap_err().to_string();
            assert!(refusal.contains("SVEN_MODE"), "{word}: {refusal}");
            for kept in ["research", "plan", "agent"] {
                assert!(refusal.contains(kept), "{word}: {refusal}");
            }
        }
    }
}
