// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The command line a sub-agent's server (`sven acp serve`) is started with:
//! the parent's terms ([`ServeTerms`]), the contract's budgets and time, and
//! the parent's confinement ([`confinement_flags`]), so a child never gets
//! more than its parent has.
//!
//! Swedish Embedded AB implements solutions for confining delegated agents to
//! the authority of their parent for its clients. If your team needs expertise
//! in least-privilege delegation for agent runtimes, you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};

use sven_hsm::ChildRunContract;
use sven_model_drivers::run_budget::RunBudgetLimits;
use sven_vocab::ApprovalMode;

/// The parent's terms the child's server is started with, beyond the
/// contract's budgets.
#[derive(Clone, Debug, Default)]
pub(super) struct ServeTerms {
    /// Tools the child's server must not offer, as the parent does not.
    pub(super) disabled_tools: Vec<String>,
    /// The parent's approval mode: under manual, every call of the child
    /// that is not read-only comes to the parent.
    pub(super) approval: ApprovalMode,
    /// The parent's `tools.deny_patterns` and `tools.auto_approve_patterns`.
    pub(super) command_patterns: Option<(Vec<String>, Vec<String>)>,
    /// The parent's chunk store, which a child briefed with chunks reads
    /// (read-only) to expand them.
    pub(super) evidence_store: Option<PathBuf>,
    /// The state root a confined child gets in place of this process's own.
    pub(super) state_root: Option<PathBuf>,
    /// The child's share of this process's run budget ([`ShareHold`]): the
    /// child may spend no more, and what it spends is charged here.
    pub(super) run_budget: RunBudgetLimits,
}

/// The `sven acp serve` arguments for a child: its model, the tools it must
/// not run, and the contract's budgets and remaining time, which the child's
/// server applies to its own configuration.
///
/// The time is rounded up, so the child's own stop never comes before the
/// parent's deadline: the parent sees the deadline first and reports it. The
/// child waits for permission answers as long as that too - its parent
/// answers them, bounded by the same deadline - or, when the contract has no
/// deadline, for its own default permission timeout: never unbounded.
pub(super) fn serve_args(
    model_override: Option<&str>,
    contract: &ChildRunContract,
    terms: &ServeTerms,
    now: std::time::Instant,
) -> Vec<String> {
    let mut args = vec!["acp".to_string(), "serve".to_string()];
    let mut flag = |name: &str, value: String| {
        args.push(format!("--{name}"));
        args.push(value);
    };
    if let Some(model) = model_override {
        flag("model", model.to_string());
    }
    if let Some(rounds) = contract.max_tool_rounds {
        flag("max-tool-rounds", rounds.to_string());
    }
    if let Some(tokens) = contract.max_output_tokens {
        flag("max-output-tokens", tokens.to_string());
    }
    if let Some(tokens) = terms.run_budget.max_completion_tokens {
        flag("max-completion-tokens", tokens.to_string());
    }
    if let Some(turns) = terms.run_budget.max_turns {
        flag("max-turns", turns.to_string());
    }
    for tool in &terms.disabled_tools {
        flag("disable-tool", tool.clone());
    }
    if terms.approval == ApprovalMode::Manual {
        flag("approval", "manual".to_string());
    }
    if let Some((deny, auto_approve)) = &terms.command_patterns {
        let patterns = serde_json::json!({"deny": deny, "auto_approve": auto_approve});
        flag("command-patterns", patterns.to_string());
    }
    if let Some(store) = &terms.evidence_store {
        flag("evidence-store", store.display().to_string());
    }
    let seconds = contract
        .remaining(now)
        .map(|left| (left.as_secs() + u64::from(left.subsec_nanos() > 0)).max(1));
    if let Some(seconds) = seconds {
        flag("wall-clock-secs", seconds.to_string());
        flag("permission-timeout-secs", seconds.to_string());
    }
    // A child is as confined as its parent: the same state root and the same
    // egress policy, which are process-wide, never the child's own choice.
    args.extend(confinement_flags(
        terms.state_root.as_deref().or(sven_roots::state_root()),
        sven_http::egress::installed().map(sven_http::egress::EgressPolicy::config),
    ));
    // A child does not recurse and has no `plan_tasks`: `tools.preload` is
    // the parent's choice of tools, not the child's.
    args.push("--no-preload".to_string());
    args
}

/// The flags of `sven acp serve` that carry a state root and an egress
/// policy to a child (`sven-acp`'s `IsolationFlags` reads them back). The
/// proxy is not among them: it goes in the environment ([`confinement_env`]).
pub fn confinement_flags(
    state_root: Option<&Path>,
    network: Option<&sven_http::egress::NetworkConfig>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(root) = state_root {
        args.extend(["--state-root".to_string(), root.display().to_string()]);
    }
    let Some(network) = network else {
        return args;
    };
    match &network.allow_hosts {
        Some(hosts) if hosts.is_empty() => args.push("--deny-egress".to_string()),
        Some(hosts) => {
            for host in hosts {
                args.extend(["--allow-host".to_string(), host.clone()]);
            }
        }
        None => {}
    }
    if let Some(bundle) = &network.ca_bundle {
        args.extend(["--ca-bundle".to_string(), bundle.display().to_string()]);
    }
    for (host, addr) in &network.resolve {
        args.extend(["--resolve".to_string(), format!("{host}={addr}")]);
    }
    args
}

/// The environment that carries a parent's egress proxy to its child:
/// `SVEN_EGRESS_PROXY`, which `sven acp serve` reads as `--egress-proxy`. Not
/// a flag, since the URL may carry the workload's credentials and a command
/// line is readable by every user of the machine.
pub fn confinement_env(
    network: Option<&sven_http::egress::NetworkConfig>,
) -> Vec<(&'static str, String)> {
    network
        .and_then(|network| network.proxy.clone())
        .map(|proxy| ("SVEN_EGRESS_PROXY", proxy))
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sven_vocab::AgentMode;

    use super::*;

    fn contract_for(mode: AgentMode) -> ChildRunContract {
        ChildRunContract::new(crate::mode_policy::session_ceiling(mode))
    }

    #[test]
    fn the_child_server_gets_the_contract_budgets() {
        let now = std::time::Instant::now();
        let contract = contract_for(AgentMode::Agent)
            .with_max_tool_rounds(12)
            .with_max_output_tokens(4096)
            .with_deadline(now + Duration::from_secs(90));
        let terms = ServeTerms {
            state_root: None,
            disabled_tools: vec!["shell".to_string()],
            approval: ApprovalMode::Manual,
            command_patterns: Some((vec!["rm -rf /*".into()], vec!["ls *".into()])),
            evidence_store: None,
            run_budget: RunBudgetLimits::default(),
        };
        let args = serve_args(Some("fast"), &contract, &terms, now);
        assert_eq!(
            args,
            [
                "acp",
                "serve",
                "--model",
                "fast",
                "--max-tool-rounds",
                "12",
                "--max-output-tokens",
                "4096",
                "--disable-tool",
                "shell",
                "--approval",
                "manual",
                "--command-patterns",
                r#"{"auto_approve":["ls *"],"deny":["rm -rf /*"]}"#,
                "--wall-clock-secs",
                "90",
                "--permission-timeout-secs",
                "90",
                "--no-preload"
            ],
            "the child gets the parent's budgets, approval mode and command patterns"
        );
        assert_eq!(
            serve_args(
                None,
                &contract_for(AgentMode::Agent),
                &ServeTerms::default(),
                now
            ),
            ["acp", "serve", "--no-preload"],
            "without a deadline the child's own bounded permission timeout applies"
        );
        // A part second rounds up: the child never stops before the parent's
        // own deadline.
        let contract =
            contract_for(AgentMode::Agent).with_deadline(now + Duration::from_millis(89_400));
        let args = serve_args(None, &contract, &ServeTerms::default(), now);
        assert_eq!(args[2..4], ["--wall-clock-secs", "90"]);
    }

    #[test]
    fn a_briefed_child_is_given_the_parents_store_and_nothing_else_is() {
        let store =
            std::path::PathBuf::from("/p/.sven/context/0b9cdb5e-7d0e-4f0e-9d6e-0d3f6a1c2b4a");
        let terms = ServeTerms {
            evidence_store: Some(store.clone()),
            ..ServeTerms::default()
        };
        let args = serve_args(
            None,
            &contract_for(AgentMode::Agent),
            &terms,
            std::time::Instant::now(),
        );
        assert_eq!(
            args,
            [
                "acp",
                "serve",
                "--evidence-store",
                store.to_str().unwrap(),
                "--no-preload"
            ]
        );
    }

    #[test]
    fn a_child_is_handed_what_is_left_of_the_run_budget() {
        let terms = ServeTerms {
            run_budget: RunBudgetLimits {
                max_completion_tokens: Some(700),
                max_turns: Some(3),
            },
            ..ServeTerms::default()
        };
        let args = serve_args(
            None,
            &contract_for(AgentMode::Agent),
            &terms,
            std::time::Instant::now(),
        );
        assert_eq!(
            args[2..6],
            ["--max-completion-tokens", "700", "--max-turns", "3"]
        );
    }
}
