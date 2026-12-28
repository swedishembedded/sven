// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
mod cli;
mod run;

use std::sync::Arc;

use clap::Parser;
use cli::{Cli, Commands, DecisionsCommands, DoctorCommands};

use run::agent::run_agent_command;
use run::agent_dispatch::run_agent_dispatch_command;
use run::auth::run_auth_command;
use run::chats::{export_chats, print_chats, run_export_command, run_migrate_sessions_command};
use run::ci::run_ci;
use run::config::{run_config_command, run_init};
use run::decisions::{run_decisions_models, run_doctor_decisions};
#[cfg(feature = "document")]
use run::document::run_document_command;
use run::harness::run_harness_command;
use run::ledger::run_ledger_command;
use run::logging::init_logging;
use run::media::run_media_command;
use run::models::{list_models_cmd, list_providers_cmd};
use run::provider_doctor::run_doctor_provider;
use run::questions::run_questions_command;
use run::task::run_task_command;
// `run_acp_command`/`run_mcp_command` live in `sven-acp`/`sven-mcp`, shared
// verbatim with the standalone binaries.
use run::oauth::run_oauth_callback;
use run::pipeline::{run_map_command, run_reduce_command, run_tee_command};
#[cfg(all(feature = "tui", feature = "network"))]
use run::remote::attached_agent;
#[cfg(feature = "network")]
use run::remote::{attach_remote_conversation, run_remote_host, show_remote_conversation};
use run::tool::run_tool_command;
#[cfg(feature = "tui")]
use run::tui::run_tui;
#[cfg(feature = "network")]
use sven_acp::cli::run_acp_command;
use sven_frontend::Settings;
#[cfg(feature = "network")]
use sven_mcp::cli::run_mcp_command;

/// The configuration a run starts from, with what the command line says
/// about confinement over it: `--disable-tool`, and the `network` flags,
/// which are enforced from here on by every HTTP client of the process.
fn load_settings(cli: &Cli) -> anyhow::Result<Settings> {
    let mut settings = Settings::load(cli.config.as_deref())?;
    cli.isolation.apply(&mut settings.runtime.network)?;
    settings.runtime.apply_network()?;
    // A run given its own deadline is bounded by it, not by the 300 s
    // stall defaults (a model shared by several agents may queue longer).
    if let Some(secs) = cli.run_timeout {
        settings.runtime.agent.align_stall_limits_to_run(secs);
    }
    for name in &cli.disable_tools {
        if !settings.runtime.tools.disabled.contains(name) {
            settings.runtime.tools.disabled.push(name.clone());
        }
    }
    let agent = &mut settings.runtime.agent;
    agent
        .drop_context_blocks
        .extend(cli.drop_context_blocks.iter().cloned());
    agent
        .dropped_sections()
        .map_err(|e| run::UsageError(e.to_string()))?;
    Ok(settings)
}

fn main() -> anyhow::Result<()> {
    // First, while the process has one thread: from here on nothing this run
    // starts outlives it (`sven_tools_exec::lineage`).
    sven_tools_exec::lineage::keep();
    // The TLS provider before any TLS code runs: every HTTP client and
    // library that builds one finds it in place.
    sven_http::ensure_crypto_provider();

    let cli = Cli::parse();
    // Before any file of the user's is looked for.
    cli.isolation.activate_state_root()?;
    // A document worker serves one document on its pipes and nothing else:
    // before any runtime, log or configuration (`run::document::worker`).
    #[cfg(feature = "document")]
    if let Some(Commands::Document {
        command: cli::DocumentCommands::Worker(args),
    }) = &cli.command
    {
        std::process::exit(run::document::worker(args));
    }
    // A host of `sven rc` is confined here (a hosted one to its sandbox, one
    // on a person's computer to its folder), while this process has one
    // thread: the confinement covers only threads and processes started
    // after it, and every runtime thread must be one of them.
    #[cfg(feature = "network")]
    let rc_start = run::remote::prepare(&cli, || Ok(load_settings(&cli)?.runtime))?;
    #[cfg(not(feature = "network"))]
    let rc_start = ();
    // After any confinement that must hold every thread.
    sven_tools_exec::lineage::watch_keeper();
    // An agent's async work is mostly waiting on the network, and heavy tool
    // work runs on the blocking pool, so a few workers serve any session: one
    // per core would give every process tens of idle threads (and their
    // stacks) on a large machine.
    // A headless run that fails before its session exists still leaves the
    // record `--output-trace` promises (`run::startup_failure`).
    // Never over a trace the run was asked to continue (`--trace`, or a
    // `--load-trace` of the same file): a failed load must not destroy it.
    let failure_trace = cli
        .is_headless()
        .then(|| cli.effective_output_trace().cloned())
        .flatten()
        .filter(|path| cli.trace.is_none() && cli.load_trace.as_ref() != Some(path));
    let prompt = cli.prompt.clone();
    let started = std::time::SystemTime::now();
    let result = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads())
        .enable_all()
        .build()?
        .block_on(run_cli(cli, rc_start));
    // The sessions' commands ended with the runtime.
    run::finish_outputs();
    if let (Err(error), Some(path)) = (&result, failure_trace) {
        run::record_startup_failure(&path, error, prompt.as_deref(), started);
    }
    // A refused invocation is not a crash: its message, and status 2.
    if let Err(error) = &result {
        if let Some(usage) = error.downcast_ref::<run::UsageError>() {
            eprintln!("[sven:error] {usage}");
            std::process::exit(2);
        }
    }
    result
}

/// The runtime's async workers: the cores there are, at most four.
fn worker_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| cores.get().min(MAX_WORKER_THREADS))
}

/// The most async workers a sven process runs (see `main`).
const MAX_WORKER_THREADS: usize = 4;

#[cfg(feature = "network")]
type RcStart = Option<run::remote::RcStart>;
#[cfg(not(feature = "network"))]
type RcStart = ();

async fn run_cli(cli: Cli, rc_start: RcStart) -> anyhow::Result<()> {
    #[cfg(not(feature = "network"))]
    let () = rc_start;
    // Before anything runs: manual approval without a person to ask fails
    // here, never by hanging at the first prompt.
    cli.check_approval()?;
    if let Err(why) = cli.check_interactive() {
        return Err(run::UsageError(why).into());
    }
    if let Err(why) = cli.goal_terms() {
        return Err(run::UsageError(why).into());
    }
    if let Err(why) = cli.decoding() {
        return Err(run::UsageError(why).into());
    }

    // In TUI mode writing to stderr corrupts the display.
    // Suppress all tracing output unless the caller explicitly opts in by
    // setting SVEN_LOG_FILE (writes to that file) or by passing --verbose
    // (writes to stderr - only useful with headless / CI mode).
    let is_interactive = !cli.is_headless() && cli.command.is_none();
    #[cfg(feature = "network")]
    let is_server = matches!(
        &cli.command,
        Some(Commands::Mcp {
            command: cli::McpCommands::Serve { .. }
        }) | Some(Commands::Acp { .. })
    );
    #[cfg(not(feature = "network"))]
    let is_server = false;
    init_logging(cli.verbose, is_interactive, is_server);
    if let Some(path) = &cli.record_requests {
        sven_model_drivers::request_log::install(path)?;
    }

    // Handle subcommands first (before loading config)
    if let Some(cmd) = &cli.command {
        match cmd {
            Commands::Tool { command } => {
                let config = load_settings(&cli)?.runtime;
                return run_tool_command(command, &config).await;
            }
            Commands::Media { command } => {
                return run_media_command(command, cli.config.as_deref()).await
            }
            Commands::Doctor {
                command: DoctorCommands::Decisions { json },
            } => {
                let config = load_settings(&cli)?.runtime;
                return run_doctor_decisions(&config, *json).await;
            }
            Commands::Doctor {
                command: DoctorCommands::Provider { json },
            } => {
                let mut config = load_settings(&cli)?.runtime;
                if let Some(m) = &cli.model {
                    config.model = config.resolve_model(m);
                }
                return run_doctor_provider(&config, *json).await;
            }
            Commands::Decisions {
                command: DecisionsCommands::Models { json },
            } => {
                let config = load_settings(&cli)?.runtime;
                return run_decisions_models(&config, *json).await;
            }
            Commands::CommandList { command } => {
                let cli::CommandsCommands::List { json, target } = command;
                return run::catalog::commands_list(*json, *target);
            }
            Commands::Skills { command } => {
                return match command {
                    cli::SkillsCommands::List { json, target } => {
                        run::catalog::skills_list(*json, *target)
                    }
                    cli::SkillsCommands::Pull { path, force } => {
                        let settings = load_settings(&cli)?;
                        run::catalog::skills_pull(settings.runtime, path, *force).await
                    }
                    cli::SkillsCommands::Publish { path } => {
                        let settings = load_settings(&cli)?;
                        run::catalog::skills_publish(settings.runtime, path).await
                    }
                };
            }
            Commands::Catalog { command } => {
                return match command {
                    cli::CatalogCommands::List { json, target, kind } => {
                        run::catalog::catalog_list(*json, *target, kind.as_deref())
                    }
                    cli::CatalogCommands::Inspect { name, json, target } => {
                        run::catalog::catalog_inspect(name, *json, *target)
                    }
                    cli::CatalogCommands::Menu {
                        json,
                        target,
                        builtin_only,
                    } => run::catalog::catalog_menu(*json, *target, *builtin_only),
                    cli::CatalogCommands::Inbox {
                        json,
                        reject,
                        share,
                        organisation,
                        revoke,
                    } => {
                        let change = match (reject, share, revoke) {
                            (Some(id), _, _) => Some(run::catalog::InboxChange::Reject(id.clone())),
                            (_, Some(id), _) => Some(run::catalog::InboxChange::Share {
                                id: id.clone(),
                                organisation: *organisation,
                            }),
                            (_, _, Some(id)) => Some(run::catalog::InboxChange::Revoke(id.clone())),
                            _ => None,
                        };
                        let runtime = match change {
                            Some(
                                run::catalog::InboxChange::Share { .. }
                                | run::catalog::InboxChange::Revoke(_),
                            ) => Some(load_settings(&cli)?.runtime),
                            _ => None,
                        };
                        run::catalog::catalog_inbox(*json, change, runtime).await
                    }
                    cli::CatalogCommands::Doctor { json, target } => {
                        run::catalog::catalog_doctor(*json, *target)
                    }
                };
            }
            Commands::Agent { command } => {
                let mut config = load_settings(&cli)?.runtime;
                if let Some(m) = &cli.model {
                    config.model = config.resolve_model(m);
                }
                return run_agent_command(command, config).await;
            }
            #[cfg(feature = "network")]
            Commands::Mcp { command } => {
                return run_mcp_command(command).await;
            }
            #[cfg(feature = "network")]
            Commands::Acp { command } => {
                return run_acp_command(command).await;
            }
            #[cfg(feature = "network")]
            Commands::Rc(args) => {
                match rc_start {
                    Some(run::remote::RcStart::Hosted(hosted)) => {
                        return run::remote::announce_refusal(
                            run::remote::run_hosted_host(hosted).await,
                        );
                    }
                    Some(run::remote::RcStart::Folder(folder)) => {
                        return run::remote::announce_refusal(run_remote_host(args, folder).await);
                    }
                    None => {}
                }
                match &args.action {
                    Some(cli::RcAction::Show {
                        conversation,
                        follow,
                    }) => return show_remote_conversation(*conversation, *follow).await,
                    Some(cli::RcAction::Export {
                        conversations,
                        all,
                        out,
                    }) => {
                        return run::export::export_conversations(
                            conversations,
                            *all,
                            out.as_deref(),
                        )
                        .await;
                    }
                    Some(cli::RcAction::Attach {
                        conversation,
                        tui: false,
                    }) => {
                        return attach_remote_conversation(*conversation).await;
                    }
                    #[cfg(feature = "tui")]
                    Some(cli::RcAction::Attach {
                        conversation,
                        tui: true,
                    }) => {
                        let conversation = *conversation;
                        let settings = load_settings(&cli)?;
                        let task = attached_agent(conversation)?;
                        return run_tui(cli, settings, Some(task)).await;
                    }
                    #[cfg(not(feature = "tui"))]
                    Some(cli::RcAction::Attach { tui: true, .. }) => {
                        anyhow::bail!("this sven was built without the full-screen UI");
                    }
                    // Prepared before the runtime started (`run::remote::prepare`).
                    None => unreachable!("a host of sven rc is prepared before it runs"),
                }
            }
            Commands::Completions { shell } => {
                cli::print_completions(*shell);
                return Ok(());
            }
            Commands::ShowConfig => {
                let settings = load_settings(&cli)?;
                println!("{}", serde_yaml::to_string(&settings).unwrap_or_default());
                return Ok(());
            }
            Commands::OauthCallback { url } => {
                return run_oauth_callback(url).await;
            }
            #[cfg(unix)]
            Commands::Attach {
                socket,
                tui,
                events,
            } => {
                if *events {
                    return run::attach::follow_events(socket).await;
                }
                if !*tui {
                    return run::attach::attach_session(socket).await;
                }
                #[cfg(feature = "tui")]
                {
                    let task = run::attach::attached_agent(socket).await?;
                    let settings = load_settings(&cli)?;
                    return run_tui(cli, settings, Some(task)).await;
                }
                #[cfg(not(feature = "tui"))]
                anyhow::bail!("this sven was built without the full-screen UI");
            }
            #[cfg(not(unix))]
            Commands::Attach { .. } => {
                anyhow::bail!("sven attach needs Unix sockets, which this platform lacks");
            }
            Commands::Chats { limit, action } => {
                match action {
                    None => print_chats(*limit),
                    Some(cli::ChatsAction::Export { ids, out, .. }) => export_chats(ids, out)?,
                }
                return Ok(());
            }
            Commands::Replay(cli::ReplayArgs {
                file,
                list,
                request,
                repeat,
                seed,
                reported_seed,
                variant,
                json,
            }) => {
                let mut config = load_settings(&cli)?.runtime;
                if let Some(m) = &cli.model {
                    config.model = config.resolve_model(m);
                }
                let seed = match (seed, reported_seed) {
                    (Some(s), _) => run::replay::ReplaySeed::Fixed(*s),
                    (None, true) => run::replay::ReplaySeed::Reported,
                    (None, false) => run::replay::ReplaySeed::AsRecorded,
                };
                let options = run::replay::ReplayOptions {
                    index: *request,
                    repeat: *repeat,
                    seed,
                    json: *json,
                    variant: variant.clone(),
                };
                return run::replay::run_replay_command(file, *list, &options, &config).await;
            }
            Commands::Ledger { file, json } => {
                return run_ledger_command(file, *json);
            }
            #[cfg(feature = "network")]
            Commands::Share { session } => {
                return run::share::share_session(session).await;
            }
            Commands::Export { dir, server } => {
                return run_export_command(dir, *server).await;
            }
            Commands::MigrateSessions { dry_run } => {
                return run_migrate_sessions_command(*dry_run);
            }
            Commands::AgentDispatch => {
                let config = Arc::new(load_settings(&cli)?.runtime);
                return run_agent_dispatch_command(config).await;
            }
            Commands::Map {
                template,
                concurrency,
                model,
                output_format,
                separator,
            } => {
                return run_map_command(
                    template,
                    *concurrency,
                    model.as_deref(),
                    output_format,
                    separator.as_deref(),
                )
                .await;
            }
            Commands::Tee {
                commands,
                shell,
                separator,
            } => {
                return run_tee_command(commands, shell, separator.as_deref()).await;
            }
            Commands::Reduce {
                prompt,
                model,
                output_format,
                preamble,
            } => {
                return run_reduce_command(
                    prompt,
                    model.as_deref(),
                    output_format,
                    preamble.as_deref(),
                )
                .await;
            }
            #[cfg(feature = "document")]
            Commands::Document { command } => {
                let config = load_settings(&cli)?.runtime;
                let code = run_document_command(command, &config).await?;
                if code != 0 {
                    std::process::exit(code);
                }
                return Ok(());
            }
            Commands::Questions { command } => {
                return run_questions_command(command);
            }
            // Offline by construction: no Settings, no config, no model.
            Commands::Harness { command } => {
                let code = run_harness_command(command).await;
                if code != 0 {
                    std::process::exit(code);
                }
                return Ok(());
            }
            Commands::Task { command } => {
                let config = load_settings(&cli)?.runtime;
                return run_task_command(command, &config).await;
            }
            Commands::ListModels { provider, json } => {
                let config = load_settings(&cli)?.runtime;
                return list_models_cmd(&config, provider.as_deref(), *json).await;
            }
            Commands::Auth { command } => {
                return run_auth_command(command).await;
            }
            Commands::Init => {
                return run_init();
            }
            Commands::Config { command } => {
                return run_config_command(command, cli.config.as_deref());
            }
            Commands::ListProviders { verbose, json } => {
                return list_providers_cmd(*verbose, *json);
            }
        }
    }

    // A session with no configuration file at all still starts (a local
    // brain server, a stored key), but the person is told how to make one.
    if cli.config.is_none() {
        let here = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        if sven_config::layer_files(&here).is_empty() {
            eprintln!(
                "sven: no configuration file found; run `sven init` to write a .sven.yaml here"
            );
        }
    }
    let mut settings = load_settings(&cli)?;
    // Every completion of this run, delegated children's included, is held
    // to `agent.max_completion_tokens` and `agent.max_turns`.
    sven_model_drivers::run_budget::install(settings.runtime.agent.run_budget())?;
    cli.disclosure.apply(&mut settings.runtime);
    #[cfg(feature = "network")]
    sven_bootstrap::connectors::add_signed_in(&mut settings.runtime);
    if let Some(mode) = cli.context_assembly {
        settings.runtime.context.assembly.mode = mode.into();
    }
    for name in &cli.preload_tools {
        if !settings.runtime.tools.preload.contains(name) {
            settings.runtime.tools.preload.push(name.clone());
        }
    }
    if let Some(mode) = cli.orchestration {
        settings.runtime.agent.orchestration = mode.into();
    }
    if let Some(profile) = cli.profile {
        settings.runtime.agent.profile = profile.into();
    }

    if cli.is_headless() {
        run_ci(cli, Arc::new(settings.runtime)).await
    } else if cli.control_socket.is_some() {
        Err(run::UsageError(
            "--control-socket serves a headless run; add --headless, and follow it with \
             `sven attach PATH` (--tui for the full-screen UI)"
                .into(),
        )
        .into())
    } else {
        #[cfg(feature = "tui")]
        {
            run_tui(cli, settings, None).await
        }
        #[cfg(not(feature = "tui"))]
        {
            anyhow::bail!(
                "sven was built without the 'tui' feature; pass --headless, a PROMPT, or -f WORKFLOW.md, or rebuild with --features tui"
            );
        }
    }
}
