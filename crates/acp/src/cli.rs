// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `sven acp` clap grammar and handler, reusable both by the monolithic
//! `sven` binary's `Commands::Acp` dispatch and the standalone `sven-acp`
//! binary.

use clap::Subcommand;

/// `sven acp` subcommands.
#[derive(Subcommand, Debug)]
pub enum AcpCommands {
    /// Expose sven as a full ACP agent over stdio.
    ///
    /// Starts an Agent Client Protocol server that speaks JSON-RPC 2.0 on
    /// stdin/stdout.  Any ACP-compatible IDE (JetBrains, Zed, VS Code with an
    /// ACP extension) can launch sven as a subprocess and interact with it as
    /// a first-class AI coding agent with sessions, streaming, plans, and mode
    /// switching.
    ///
    ///   JetBrains / Zed / VS Code (`acp.json`):
    ///
    ///   { "agents": { "sven": { "command": "sven", "args": ["acp", "serve"] } } }
    ///
    /// The server blocks until stdin reaches EOF (i.e. until the IDE
    /// disconnects the subprocess).
    Serve {
        /// Override the model used by this ACP server instance.
        ///
        /// Accepts a bare model name ("claude-sonnet-4-6") or a
        /// "provider/model" pair ("anthropic/claude-sonnet-4-6").
        ///
        /// The task tool passes the parent agent's current model here so that
        /// sub-agents automatically inherit the same model.
        ///
        /// May also be set via the SVEN_MODEL environment variable.
        #[arg(long, env = "SVEN_MODEL", value_name = "MODEL")]
        model: Option<String>,

        /// Override only the provider without changing the model name.
        ///
        /// May also be set via the SVEN_PROVIDER environment variable.
        #[arg(long, env = "SVEN_PROVIDER", value_name = "PROVIDER")]
        provider: Option<String>,

        /// Lowers `agent.max_tool_rounds` to at most `N` tool rounds a turn.
        ///
        /// The task tool passes its sub-agent's budget here, so a sub-agent
        /// never takes more rounds than the session that started it.
        #[arg(long, value_name = "N")]
        max_tool_rounds: Option<u32>,

        /// Lowers the model's output-token cap to at most `TOKENS` a response.
        #[arg(long, value_name = "TOKENS")]
        max_output_tokens: Option<u32>,

        /// Lowers `agent.max_completion_tokens` to at most `TOKENS` for every
        /// completion this server makes. The task tool passes what is left of
        /// its own run's budget.
        #[arg(long, value_name = "TOKENS")]
        max_completion_tokens: Option<u64>,

        /// Lowers `agent.max_turns` to at most `N` completions of this server.
        #[arg(long, value_name = "N")]
        max_turns: Option<u32>,

        /// Stops serving, and every session with it, after `SECS` seconds.
        #[arg(long, value_name = "SECS")]
        wall_clock_secs: Option<u64>,

        /// Tools, by name, this server's sessions never offer nor run, on top
        /// of `tools.disabled`. Repeatable.
        #[arg(long = "disable-tool", value_name = "NAME")]
        disable_tools: Vec<String>,

        #[command(flatten)]
        isolation: sven_frontend::isolation::IsolationFlags,

        /// Ignores `tools.preload`: the sessions of a delegated child start
        /// with only the core tools loaded, as the model that delegated to it
        /// chose its tools, not the child.
        #[arg(long)]
        no_preload: bool,

        /// How long a tool call waits for the client's permission answer
        /// before it is denied (default 60, at least 1: a client that never
        /// answers must not stall the session).
        #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
        permission_timeout_secs: Option<u64>,

        /// Whether a session's tool calls wait for the client's permission.
        /// `auto` (default): a tool whose policy is `Ask` (shell, file
        /// writes, MCP tools) is put to the client. `manual`: every call that
        /// is not read-only is - how a `task` parent under manual approval
        /// sees its sub-agent's calls. Either way the request names the
        /// call's capability in its `_meta` (`sven.capability`).
        #[arg(long, value_enum, default_value = "auto")]
        approval: sven_vocab::ApprovalMode,

        /// Replaces `tools.deny_patterns` and `tools.auto_approve_patterns`
        /// with `{"deny": [...], "auto_approve": [...]}`. The `task` tool
        /// passes its session's patterns, so a sub-agent is held to them.
        #[arg(long, value_name = "JSON", value_parser = parse_command_patterns)]
        command_patterns: Option<CommandPatterns>,

        /// The chunk store of the session that delegated to this one, opened
        /// read-only so the briefed chunks can be expanded. Only the shape of a
        /// session store (`<root>/.sven/context/<session id>`) is accepted.
        #[arg(long, value_name = "DIR", value_parser = sven_bootstrap::evidence_store_path)]
        evidence_store: Option<std::path::PathBuf>,

        /// The parent's conversation of the sven service, so what this
        /// server's models make is that conversation's too
        /// (`tools.media.session`). The `task` tool passes its session's;
        /// never wider than the parent's, since the child runs with the same
        /// sign-in.
        #[arg(long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        media_session: Option<String>,

        /// Read the parent's terms (`ParentTerms`, one JSON line) from stdin
        /// before serving: its allow list, its limits and the endpoints and
        /// key it works with, which this server is then held to. The `task`
        /// tool of a parent held to an allow list (a hosted session) sends
        /// them, so the key never reaches a file or the environment.
        #[arg(long)]
        parent_terms_stdin: bool,

        /// Read the egress proxy (`--egress-proxy`'s URL) from the first line
        /// of stdin, before the parent's terms: a parent hands its child its
        /// proxy there, since the URL may carry the workload's credentials
        /// and a command line is readable by every user of the machine.
        #[arg(long)]
        egress_proxy_stdin: bool,
    },
}

/// The most a parent's terms line may hold.
const MAX_TERMS_BYTES: usize = 64 * 1024;

/// The parent's terms, from their line of stdin (after the egress proxy's,
/// when one is sent), read without consuming the ACP stream after it.
fn read_parent_terms() -> anyhow::Result<sven_bootstrap::task_tool::ParentTerms> {
    Ok(serde_json::from_slice(&read_stdin_line(
        "the parent's terms",
        MAX_TERMS_BYTES,
    )?)?)
}

/// The most an egress proxy line may hold.
const MAX_PROXY_BYTES: usize = 4 * 1024;

/// The egress proxy a parent sends first on stdin (`--egress-proxy-stdin`).
fn read_egress_proxy() -> anyhow::Result<String> {
    let line = String::from_utf8(read_stdin_line("the egress proxy", MAX_PROXY_BYTES)?)?;
    let proxy = line.trim();
    anyhow::ensure!(!proxy.is_empty(), "the parent sent no egress proxy");
    Ok(proxy.to_string())
}

/// One line of stdin, read a byte at a time so that nothing of the ACP
/// stream after it is consumed.
fn read_stdin_line(what: &str, max: usize) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    let mut stdin = std::io::stdin().lock();
    loop {
        anyhow::ensure!(stdin.read(&mut byte)? == 1, "stdin ended before {what}");
        if byte[0] == b'\n' {
            break;
        }
        anyhow::ensure!(line.len() < max, "{what} is longer than {max} bytes");
        line.push(byte[0]);
    }
    Ok(line)
}

/// Shell-command patterns a parent hands its sub-agent (`--command-patterns`).
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandPatterns {
    /// `tools.deny_patterns`.
    pub deny: Vec<String>,
    /// `tools.auto_approve_patterns`.
    pub auto_approve: Vec<String>,
}

fn parse_command_patterns(json: &str) -> Result<CommandPatterns, String> {
    serde_json::from_str(json).map_err(|e| format!("not a command-pattern object: {e}"))
}

/// Holds `config` to the budgets a parent handed down: each only ever
/// lowers what the configuration allows. The output cap is a bound on the
/// served model's own cap - configured, or the one its endpoint served - never a
/// replacement for it.
fn apply_budgets(
    config: &mut sven_bootstrap::Config,
    max_tool_rounds: Option<u32>,
    max_output_tokens: Option<u32>,
    disable_tools: &[String],
) {
    if let Some(rounds) = max_tool_rounds {
        config.agent.max_tool_rounds = config.agent.max_tool_rounds.min(rounds);
    }
    if let Some(tokens) = max_output_tokens {
        let own = config.model.max_output_tokens.or_else(|| {
            sven_model::catalog::lookup(&config.model.provider, &config.model.name)
                .and_then(|entry| entry.max_output_tokens)
        });
        config.model.max_output_tokens = Some(own.map_or(tokens, |own| own.min(tokens)));
    }
    for name in disable_tools {
        if !config.tools.disabled.contains(name) {
            config.tools.disabled.push(name.clone());
        }
    }
}

/// Holds `config` to the run budget a parent handed down, only ever lowering
/// what the configuration allows.
fn apply_run_budget(
    config: &mut sven_bootstrap::Config,
    handed: sven_model_drivers::run_budget::RunBudgetLimits,
) {
    fn lower<T: Ord + Copy>(own: Option<T>, handed: Option<T>) -> Option<T> {
        match (own, handed) {
            (Some(own), Some(handed)) => Some(own.min(handed)),
            (own, handed) => own.or(handed),
        }
    }
    let agent = &mut config.agent;
    agent.max_completion_tokens = lower(agent.max_completion_tokens, handed.max_completion_tokens);
    agent.max_turns = lower(agent.max_turns, handed.max_turns);
}

/// Runs a `sven acp` subcommand.
pub async fn run_acp_command(cmd: &AcpCommands) -> anyhow::Result<()> {
    match cmd {
        AcpCommands::Serve {
            model,
            provider,
            max_tool_rounds,
            max_output_tokens,
            max_completion_tokens,
            max_turns,
            wall_clock_secs,
            disable_tools,
            no_preload,
            permission_timeout_secs,
            approval,
            command_patterns,
            evidence_store,
            media_session,
            parent_terms_stdin,
            egress_proxy_stdin,
            isolation,
        } => {
            isolation.activate_state_root()?;
            let mut config = sven_bootstrap::Config::load(None)?;
            isolation.apply(&mut config.network)?;
            // First on stdin, before the parent's terms.
            if *egress_proxy_stdin {
                config.network.proxy = Some(read_egress_proxy()?);
            }
            config.apply_network()?;
            sven_bootstrap::connectors::add_signed_in(&mut config);
            // Held to a parent's terms: its memory, which will hold the
            // parent's key, is kept from other processes first.
            let terms = if *parent_terms_stdin {
                sven_tools_exec::confine::keep_memory_private()?;
                Some(read_parent_terms()?)
            } else {
                None
            };
            if let Some(ref name) = model {
                config.model = config.resolve_model(name);
            }
            if let Some(ref prov) = provider {
                config.model.provider = prov.clone();
            }
            apply_budgets(
                &mut config,
                *max_tool_rounds,
                *max_output_tokens,
                disable_tools,
            );
            apply_run_budget(
                &mut config,
                sven_model_drivers::run_budget::RunBudgetLimits {
                    max_completion_tokens: *max_completion_tokens,
                    max_turns: *max_turns,
                },
            );
            // Every session this process serves shares the one budget.
            sven_model_drivers::run_budget::install(config.agent.run_budget())?;
            if *no_preload {
                config.tools.preload.clear();
            }
            if let Some(patterns) = command_patterns {
                config.tools.deny_patterns = patterns.deny.clone();
                config.tools.auto_approve_patterns = patterns.auto_approve.clone();
            }
            config.context.evidence_store = evidence_store.clone();
            if let Some(session) = media_session {
                config.tools.media.session = Some(session.clone());
            }
            if let Some(terms) = &terms {
                terms.apply(&mut config);
                // The parent's model, by the name its endpoint knows it by.
                if let (Some(_), Some(name)) = (&terms.model, model) {
                    config.model.name = terms.model_name(name).to_owned();
                }
            }
            let permission_timeout = permission_timeout_secs.map_or(
                crate::agent::DEFAULT_PERMISSION_TIMEOUT,
                std::time::Duration::from_secs,
            );
            // A person's editor reports their presence with the computer's
            // sign-in; a sub-agent another sven started has nobody at it.
            let kind =
                sven_control::presence::ClientKind::of(sven_control::presence::Surface::AcpServe {
                    sub_agent: *parent_terms_stdin
                        || sven_bootstrap::context::running_as_subagent(),
                });
            let presence = sven_remote::presence::start_signed_in(kind);
            let serving = crate::serve_stdio_with(
                std::sync::Arc::new(config),
                permission_timeout,
                *approval,
                presence
                    .as_ref()
                    .map(sven_remote::presence::Presence::activity),
            );
            let served = match wall_clock_secs {
                Some(secs) => tokio::time::timeout(std::time::Duration::from_secs(*secs), serving)
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("wall-clock budget of {secs}s spent"))),
                None => serving.await,
            };
            if let Some(presence) = presence {
                presence.end().await;
            }
            served
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        acp: AcpCommands,
    }

    #[test]
    fn a_parent_budget_reaches_the_served_config_and_only_lowers_it() {
        let cli = Cli::try_parse_from([
            "sven",
            "serve",
            "--max-tool-rounds",
            "7",
            "--max-output-tokens",
            "2048",
            "--wall-clock-secs",
            "60",
            "--disable-tool",
            "shell",
            "--no-preload",
        ])
        .expect("the flags parse");
        let AcpCommands::Serve {
            max_tool_rounds,
            max_output_tokens,
            wall_clock_secs,
            disable_tools,
            no_preload,
            ..
        } = cli.acp;
        assert!(no_preload);
        assert_eq!(wall_clock_secs, Some(60));

        let mut config = sven_bootstrap::Config::default();
        config.model.max_output_tokens = Some(8192);
        config.tools.disabled = vec!["web_fetch".into()];
        apply_budgets(
            &mut config,
            max_tool_rounds,
            max_output_tokens,
            &disable_tools,
        );
        assert_eq!(config.agent.max_tool_rounds, 7);
        assert_eq!(config.model.max_output_tokens, Some(2048));
        assert_eq!(
            config.tools.disabled,
            ["web_fetch", "shell"],
            "disabling only adds"
        );

        let mut config = sven_bootstrap::Config::default();
        config.agent.max_tool_rounds = 3;
        config.model.max_output_tokens = Some(1000);
        apply_budgets(&mut config, Some(50), Some(8000), &[]);
        assert_eq!(config.agent.max_tool_rounds, 3);
        assert_eq!(config.model.max_output_tokens, Some(1000));
    }

    #[test]
    fn a_parent_run_budget_only_lowers_the_served_one() {
        let cli = Cli::try_parse_from([
            "sven",
            "serve",
            "--max-completion-tokens",
            "900",
            "--max-turns",
            "4",
        ])
        .expect("the flags parse");
        let AcpCommands::Serve {
            max_completion_tokens,
            max_turns,
            ..
        } = cli.acp;
        let handed = sven_model_drivers::run_budget::RunBudgetLimits {
            max_completion_tokens,
            max_turns,
        };
        let mut config = sven_bootstrap::Config::default();
        apply_run_budget(&mut config, handed);
        assert_eq!(
            (config.agent.max_completion_tokens, config.agent.max_turns),
            (Some(900), Some(4))
        );
        let mut config = sven_bootstrap::Config::default();
        config.agent.max_completion_tokens = Some(500);
        config.agent.max_turns = Some(10);
        apply_run_budget(&mut config, handed);
        assert_eq!(
            (config.agent.max_completion_tokens, config.agent.max_turns),
            (Some(500), Some(4))
        );
    }

    #[test]
    fn a_parent_output_cap_never_raises_the_served_model_catalog_cap() {
        let entry = sven_model::catalog::ModelCatalogEntry {
            max_output_tokens: Some(4096),
            ..sven_model::catalog::ModelCatalogEntry::bare("acp-cap-test", "capped")
        };
        sven_model::catalog::cache_seed([entry.clone()]);
        let mut config = sven_bootstrap::Config::default();
        config.model.provider = entry.provider.clone();
        config.model.name = entry.id.clone();
        config.model.max_output_tokens = None;
        apply_budgets(&mut config, None, Some(u32::MAX), &[]);
        assert_eq!(config.model.max_output_tokens, entry.max_output_tokens);
    }

    #[test]
    fn a_child_is_handed_its_parents_media_session_by_flag() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(args).map(|cli| {
                let AcpCommands::Serve { media_session, .. } = cli.acp;
                media_session
            })
        };
        assert_eq!(
            parse(&["sven", "serve", "--media-session", "conv-1"]).unwrap(),
            Some("conv-1".to_owned())
        );
        assert_eq!(parse(&["sven", "serve"]).unwrap(), None);
        assert!(parse(&["sven", "serve", "--media-session", ""]).is_err());
    }

    #[test]
    fn only_a_session_store_is_accepted_as_the_delegating_evidence() {
        let parse = |dir: &str| {
            Cli::try_parse_from(["sven", "serve", "--evidence-store", dir]).map(|cli| {
                let AcpCommands::Serve { evidence_store, .. } = cli.acp;
                evidence_store
            })
        };
        let ok = "/p/.sven/context/0b9cdb5e-7d0e-4f0e-9d6e-0d3f6a1c2b4a";
        assert_eq!(parse(ok).unwrap(), Some(ok.into()));
        assert!(parse("/etc").is_err());
        assert!(parse("/p/.sven/context/../../../etc").is_err());
    }
}
