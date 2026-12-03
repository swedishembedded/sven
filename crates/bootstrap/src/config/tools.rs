// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `tools:` section of the configuration file.
//!
//! The section is assembled here, where the tools are, but each tool's own
//! settings are owned by the crate that implements it: `web` and `lints` by
//! `sven-tools-web`, `memory` by `sven-tools-ctx`, `gdb` by `sven-tools-gdb`,
//! `asr` by `sven-tools-fs` and `context` by [`crate::context_query`]. What
//! is left - the shell command patterns, the tools a session never offers and
//! the shell's timeout - is read here.
//!
//! Swedish Embedded AB implements permissioned tool sets for agents for its
//! clients. If your team needs expertise in deciding what a language-model
//! agent may run then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sven_config::Schema;
use sven_tool_api::PathScope;
use sven_tool_registry::ToolPolicy;
use sven_tools_ctx::MemoryConfig;
use sven_tools_exec::ShellTool;
use sven_tools_fs::AsrConfig;
use sven_tools_gdb::GdbConfig;
use sven_tools_web::{LintsConfig, WebConfig};

use super::DisclosureConfig;
use crate::context_query::ContextConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    /// Automatically approve shell commands matching these glob patterns
    pub auto_approve_patterns: Vec<String>,
    /// Block shell commands matching these glob patterns
    pub deny_patterns: Vec<String>,
    /// Tools, by name, a session never offers the model and never runs -
    /// built-in, MCP or supplied by an embedding application alike.
    pub disabled: Vec<String>,
    /// Deferred tools, by name, offered in full from the first request instead
    /// of waiting for the model to load them, in this order after the core
    /// tools. A name no session tool has (or `disabled` removed) is reported
    /// once as a warning and skipped; a core tool named here changes nothing.
    /// `agent.orchestration: plan` preloads `plan_tasks` without naming it.
    /// A sub-agent does not inherit the list.
    pub preload: Vec<String>,
    /// When set, the only tools, by name, a session offers the model and
    /// runs; every other tool is removed, whoever registered it. A tool
    /// added to sven later is therefore never offered unless named here.
    /// How a host that must not touch its machine (`sven rc --hosted`)
    /// limits its sessions.
    pub only: Option<Vec<String>>,
    /// Seconds a shell call that names no `timeout_secs` may run before it
    /// is killed; `0` (the default) is no limit: a command runs until it
    /// ends or the person stops it.
    pub timeout_secs: u64,
    /// Longest wall time in seconds a single shell call may ask for through
    /// its own `timeout_secs` argument, a larger request cut to it; `0` (the
    /// default) is no ceiling.
    pub max_timeout_secs: u64,
    /// Web fetch and search configuration
    #[serde(default)]
    pub web: WebConfig,
    /// Persistent memory configuration
    #[serde(default)]
    pub memory: MemoryConfig,
    /// Linter configuration
    #[serde(default)]
    pub lints: LintsConfig,
    /// GDB debugging configuration
    #[serde(default)]
    pub gdb: GdbConfig,
    /// Memory-mapped context tools configuration (RLM pattern)
    #[serde(default)]
    pub context: ContextConfig,
    /// Speech-to-text fallback used by the `attach_file` tool when the active
    /// model cannot accept audio natively.
    #[serde(default)]
    pub asr: AsrConfig,
    /// Video generation (`models`, `run_model`): which provider, where clips
    /// are written, how long one may take.
    #[serde(default)]
    pub media: sven_tools_media::MediaConfig,
    /// How much of each tool's definition a request carries.
    #[serde(default)]
    pub disclosure: DisclosureConfig,
    /// Directories that go first on the `PATH` of the commands the `shell`
    /// tool and the harness gate runner start: the programs a served run's
    /// package brought. Set by sven itself, never read from a configuration
    /// file; the process's own `PATH` is not changed.
    #[serde(skip)]
    pub path_prefix: Vec<PathBuf>,
    /// Confines every command the `shell` tool starts to these directories
    /// and no network (Linux Landlock), refusing to run where the kernel
    /// cannot. Gates are not affected. Set by sven itself for a served run,
    /// never read from a configuration file.
    #[serde(skip)]
    pub confine: Option<sven_tools_exec::confine::CommandConfinement>,
    /// `[program, args...]`: the `shell` tool starts `program args... bash -c
    /// <command>` instead of `bash -c <command>`, in the call's working
    /// directory, so an application can run commands in its own sandbox. Set
    /// by an embedding application in code, never read from a configuration
    /// file. Refused together with [`Self::confine`] ([`Self::check_launcher`]).
    #[serde(skip)]
    pub launcher: Option<Vec<String>>,
    /// The `skill` tool never says where a skill is on this machine, only
    /// its files' paths relative to it. Set by sven itself for a hosted host
    /// (`restrict_to_hosted`), whose paths are the server's, never read from
    /// a configuration file.
    #[serde(skip)]
    pub hide_locations: bool,
}

impl ToolsConfig {
    /// Whether a session may be offered tool `name`: not disabled, and in
    /// `only` when there is one.
    #[must_use]
    pub fn offers(&self, name: &str) -> bool {
        !self.disabled.iter().any(|t| t == name)
            && self
                .only
                .as_ref()
                .is_none_or(|only| only.iter().any(|t| t == name))
    }

    /// The keys of the `tools:` section.
    #[must_use]
    pub fn schema() -> Schema {
        Schema::keys(&[
            "auto_approve_patterns",
            "deny_patterns",
            "disabled",
            "preload",
            "only",
            "timeout_secs",
            "max_timeout_secs",
        ])
        .with("web", WebConfig::schema())
        .with("memory", MemoryConfig::schema())
        .with("lints", LintsConfig::schema())
        .with("gdb", GdbConfig::schema())
        .with("asr", AsrConfig::schema())
        .with("media", sven_tools_media::MediaConfig::schema())
        .with("context", ContextConfig::schema())
        .with("disclosure", DisclosureConfig::schema())
    }

    /// Refuses a launcher together with a confinement: Landlock on the
    /// launcher would confine the sandbox manager, not the command. An
    /// application builds its engine through this check; a `shell` tool
    /// built from a section that fails it refuses every command.
    ///
    /// # Errors
    /// Both [`Self::launcher`] and [`Self::confine`] are set.
    pub fn check_launcher(&self) -> Result<(), &'static str> {
        if self.launcher.is_some() && self.confine.is_some() {
            return Err(sven_tools_exec::LAUNCHER_WITH_CONFINEMENT);
        }
        Ok(())
    }

    /// The `shell` tool this section configures, starting commands in `scope`.
    /// It has its own output buffers; a session gives it its own with
    /// [`ShellTool::with_buffers`].
    #[must_use]
    pub fn shell_tool(&self, scope: PathScope) -> ShellTool {
        ShellTool {
            timeout_secs: self.timeout_secs,
            max_timeout_secs: self.max_timeout_secs,
            scope,
            policy: Arc::new(self.policy()),
            path_prefix: self.path_prefix.clone(),
            confine: self.confine.clone(),
            launcher: self.launcher.clone(),
            ..ShellTool::default()
        }
    }

    /// What decides whether a shell command runs, asks, or is refused.
    #[must_use]
    pub fn policy(&self) -> ToolPolicy {
        ToolPolicy::from_patterns(&self.auto_approve_patterns, &self.deny_patterns)
    }
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            auto_approve_patterns: vec![
                "cat *".into(),
                "ls *".into(),
                "find *".into(),
                "rg *".into(),
                "grep *".into(),
            ],
            deny_patterns: vec!["rm -rf /*".into(), "dd if=*".into()],
            disabled: Vec::new(),
            preload: Vec::new(),
            only: None,
            timeout_secs: 0,
            max_timeout_secs: sven_tools_exec::shell::DEFAULT_MAX_TIMEOUT_SECS,
            web: WebConfig::default(),
            memory: MemoryConfig::default(),
            lints: LintsConfig::default(),
            gdb: GdbConfig::default(),
            context: ContextConfig::default(),
            asr: AsrConfig::default(),
            media: sven_tools_media::MediaConfig::default(),
            disclosure: DisclosureConfig::default(),
            path_prefix: Vec::new(),
            confine: None,
            launcher: None,
            hide_locations: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_tool_api::ApprovalPolicy;

    #[test]
    fn the_default_policy_auto_approves_reads_and_asks_for_the_rest() {
        let p = ToolsConfig::default().policy();
        assert_eq!(p.decide("cat README.md"), ApprovalPolicy::Auto);
        assert_eq!(p.decide("ls /tmp"), ApprovalPolicy::Auto);
        assert_eq!(p.decide("cargo build"), ApprovalPolicy::Ask);
        assert_eq!(p.decide("rm -rf /*"), ApprovalPolicy::Deny);
    }

    #[test]
    fn the_configured_patterns_replace_the_defaults() {
        let tools: ToolsConfig = serde_yaml::from_str(
            "auto_approve_patterns: ['make *']\ndeny_patterns: ['make clean']\n",
        )
        .unwrap();
        let p = tools.policy();
        assert_eq!(p.decide("make check"), ApprovalPolicy::Auto);
        assert_eq!(p.decide("make clean"), ApprovalPolicy::Deny);
        assert_eq!(p.decide("cat x"), ApprovalPolicy::Ask);
    }

    #[test]
    fn every_key_the_section_reads_is_known_to_its_schema() {
        // A key the section decodes but its schema omits is applied and yet
        // warned about as unrecognised, as `tools.only` was.
        let section = serde_yaml::Mapping::from_iter([(
            "tools".into(),
            serde_yaml::to_value(ToolsConfig::default()).unwrap(),
        )]);
        let doc = sven_config::ConfigDocument::from_yaml(&serde_yaml::to_string(&section).unwrap())
            .unwrap();
        let unknown = doc.unknown_keys(&super::super::Config::schema());
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    #[test]
    fn an_absent_section_keeps_its_defaults() {
        let tools: ToolsConfig = serde_yaml::from_str("timeout_secs: 45\n").unwrap();
        assert_eq!(tools.timeout_secs, 45);
        assert_eq!(
            tools.web.fetch_max_chars,
            WebConfig::default().fetch_max_chars
        );
        assert_eq!(tools.asr, AsrConfig::default());
        assert_eq!(tools.deny_patterns, ToolsConfig::default().deny_patterns);
    }
}
