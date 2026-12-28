// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Runtime environment detection utilities.
//!
//! This crate provides project-root discovery, git context collection,
//! CI environment detection, project context file loading, and skill discovery.
//!
//! These are general-purpose utilities usable by any frontend (CI runner,
//! TUI, daemon, etc.) without depending on any specific runner crate.

pub mod activation;
pub use activation::{glob_match, is_active, Activation, ActivationFacts};

pub mod display;
pub use display::{format_agents_list, format_grouped_list, format_skills_tree};

pub mod shared;
pub use shared::Shared;

pub mod agents;
pub use agents::{discover_agents, discover_agents_anchored, held_agents, AgentInfo, SharedAgents};

pub mod definitions;
pub use definitions::{
    agent_candidate, command_candidate, discover_definitions, skill_candidate, BuiltinContent,
    Definitions, Refused, Roots,
};

mod commands;
pub use commands::{discover_commands, discover_commands_anchored};
mod held_files;
pub mod loops;
pub use loops::{
    discover_loops_anchored, held_loops, loop_candidate, session_loop, LoopInfo, LoopSource,
};
mod refused;
mod skill_frontmatter;
mod skill_held;
pub use held_files::HeldFiles;
pub use skill_held::{held_commands, held_skills};
mod skill_load;
mod skill_names;
mod skill_origin;
mod skill_proposals;
pub use skill_load::{load_skill_from_disk, LoadedSkill};
pub use skill_names::resolve_skill_command;
pub use skill_origin::{SkillOrigin, CONFIG_DIRS};
pub use skill_proposals::{
    activate_proposed_skill, proposed_skills, retire_proposed_skill, write_proposal, ProposalError,
    WrittenProposal, MAX_PROPOSAL_DESCRIPTION_CHARS,
};
pub mod skills;
pub use skills::{
    add_served_skills, discover_skills, discover_skills_anchored, parse_skill_file,
    parse_skill_frontmatter, retain_skill_origins, ParsedSkill, SharedSkills, SkillInfo,
    SvenSkillMeta,
};

pub mod knowledge;
pub use knowledge::{
    check_knowledge_drift, discover_knowledge, format_drift_warnings, DriftWarning, KnowledgeInfo,
    SharedKnowledge,
};

pub mod project;
pub use project::{
    find_project_context_file, find_project_root, find_workspace_root, resolve_auto_log_path,
};

pub mod identity;
pub use identity::{workspace_identity, WorkspaceIdentity};

pub mod git;
pub use git::{
    collect_git_context, workspace_repositories, workspace_revision, GitContext, RepositoryState,
    WorkspaceRevision,
};

pub mod ci;
pub use ci::{detect_ci_context, CiContext};

/// The person's home directory, as discovery reads it: the process's state
/// root when it has one (`sven_roots`).
#[must_use]
pub fn home_for_discovery() -> Option<std::path::PathBuf> {
    sven_roots::home_dir()
}
