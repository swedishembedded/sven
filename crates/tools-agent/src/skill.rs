// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Compound `skill` tool that loads and lists agent skills on demand.
//!
//! Actions:
//! - `load` - load a named skill's full SKILL.md content into conversation context.
//! - `list` - list available skills, optionally filtered by a regex.
//! - `search` - the skills that best match a query, ranked like tool search.
//!
//! - `read` - one of a skill's bundled files (`references/x.md`), by its path
//!   relative to the skill, never outside the skill's own directory.
//!
//! The model calls `load` after recognising that a user request matches one
//! of the skills shown by `list` or listed in the system prompt's
//! `<available_skills>` block.  The `load` action returns:
//!
//! - The full SKILL.md body (everything after the frontmatter fence).
//! - The skill's bundled files (`scripts/`, `references/`, `assets/`), the first
//!   `MAX_BUNDLED_FILES` (the count of the rest is said), each by its path relative to the skill, which
//!   `read` takes.
//! - The skill's directory on this machine, so a shell can run its scripts,
//!   unless locations are hidden ([`SkillTool::hiding_locations`]): a hosted
//!   host's sandbox path says how the server lays out its accounts, which is
//!   nobody's business, and its sessions have no shell to use it with.
//! - A compact navigation hint listing **direct child sub-skills** (name +
//!   one-line description) when the skill has nested skill packages below it.

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};

use std::sync::Arc;

use sven_tool_registry::{Bm25Ranker, ToolRanker};
use sven_workspace::{SharedSkills, SkillInfo, SkillOrigin};

use sven_hsm::ToolCapability;

use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};

/// Most bundled file paths one `load` lists; the count of the rest is said.
const MAX_BUNDLED_FILES: usize = 200;

/// The most of a bundled file `read` returns.
const MAX_READ_BYTES: u64 = 256 * 1024;

/// Build the static description string for the tool, listing available skills.
fn build_description(skills: &[SkillInfo]) -> String {
    if skills.is_empty() {
        return "Load or list agent skills.\n\
                action: load | list\n\n\
                No skills are currently available."
            .to_string();
    }
    // The skills themselves are listed once, in the system prompt's
    // `<available_skills>` block; repeating them here would charge for the
    // list twice on every request.
    "Load, list, search or read agent skills. action: load | list | search | read\n\
     load: returns a skill's SKILL.md body and its bundled files. Use it \
     when the request matches an entry of <available_skills> in the system prompt; \
     pass the entry's <command> as `name`. Load at most one skill per task, and only one \
     that clearly applies.\n\
     list: skills whose command, name or description matches the `regex` (empty lists all).\n\
     search: the skills that best match a `query`, best first.\n\
     read: one of a skill's bundled files: `name` and the file's `path` as load lists it."
        .to_string()
}

/// A skill's origin as the trajectory names it.
fn trajectory_origin(origin: SkillOrigin) -> atif::SkillOrigin {
    match origin {
        SkillOrigin::System => atif::SkillOrigin::System,
        SkillOrigin::Home => atif::SkillOrigin::Home,
        SkillOrigin::Project => atif::SkillOrigin::Project,
        SkillOrigin::Ancestor => atif::SkillOrigin::Ancestor,
        SkillOrigin::Served => atif::SkillOrigin::Served,
        SkillOrigin::Proposed => atif::SkillOrigin::Proposed,
        SkillOrigin::Builtin => atif::SkillOrigin::Builtin,
        SkillOrigin::Package => atif::SkillOrigin::Package,
        SkillOrigin::Session => atif::SkillOrigin::Session,
    }
}

/// Return the direct children of `parent` in the skill hierarchy.
fn direct_children<'a>(parent: &SkillInfo, all: &'a [SkillInfo]) -> Vec<&'a SkillInfo> {
    let prefix = format!("{}/", parent.command);
    all.iter()
        .filter(|s| s.command.starts_with(&prefix) && !s.command[prefix.len()..].contains('/'))
        .collect()
}

/// Build a compact `<sub_skills>` navigation block listing direct child skills.
fn build_sub_skills_hint(parent: &SkillInfo, all: &[SkillInfo]) -> String {
    let children = direct_children(parent, all);
    if children.is_empty() {
        return String::new();
    }

    let lines: Vec<String> = children
        .iter()
        .map(|child| {
            let one_liner = child.description.lines().next().unwrap_or("").trim();
            format!(
                "  <sub_skill command=\"{}\" name=\"{}\">{}</sub_skill>",
                child.command, child.name, one_liner
            )
        })
        .collect();

    format!(
        "\n\n<sub_skills>\n\
         <!-- Call skill(action=load, name=<command>) to load any sub-skill's full instructions. -->\n\
         {}\n\
         </sub_skills>",
        lines.join("\n")
    )
}

/// Compound skill tool - load and list agent skills.
pub struct SkillTool {
    /// Live-refreshable skill collection shared with the TUI.
    skills: SharedSkills,
    /// Pre-computed description string (may be slightly stale after a refresh;
    /// the system prompt's `<available_skills>` block is always current).
    description: String,
    /// Orders the skills `search` returns; BM25 unless replaced.
    ranker: Arc<dyn ToolRanker>,
    /// Whether `load` leaves out where a skill is on this machine.
    hide_locations: bool,
}

impl SkillTool {
    /// Create a new `SkillTool` from a [`SharedSkills`] instance.
    pub fn new(skills: SharedSkills) -> Self {
        let description = build_description(&skills.get());
        Self {
            skills,
            description,
            ranker: Arc::new(Bm25Ranker),
            hide_locations: false,
        }
    }

    /// Never says where a skill is on this machine: for a host whose paths
    /// are the server's own (`sven rc --hosted`). Its files are still listed,
    /// and read, by their paths relative to the skill.
    #[must_use]
    pub fn hiding_locations(mut self, hide: bool) -> Self {
        self.hide_locations = hide;
        self
    }

    /// Orders `search` results with `ranker` instead of BM25.
    #[must_use]
    pub fn with_ranker(mut self, ranker: Arc<dyn ToolRanker>) -> Self {
        self.ranker = ranker;
        self
    }
}

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn summary(&self) -> &str {
        "Load, list or search agent skills, task-specific instructions bundled with the project."
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["load", "list", "search", "read"],
                    "description": "load, list, search or read"
                },
                "name": {
                    "type": "string",
                    "description": "[load, read] The skill's command, e.g. \"sven/plan\""
                },
                "path": {
                    "type": "string",
                    "description": "[read] A bundled file's path as load lists it, e.g. \"references/guide.md\""
                },
                "regex": {
                    "type": "string",
                    "description": "[list] Filter; empty lists all"
                },
                "query": {
                    "type": "string",
                    "description": "[search] What the task needs, in your own words"
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let action = match call.args.get("action").and_then(|v| v.as_str()) {
            Some(a) => a.to_string(),
            None => return ToolOutput::err(&call.id, "missing required parameter 'action'"),
        };

        match action.as_str() {
            "load" => self.exec_load(call).await,
            "list" => self.exec_list(call).await,
            "search" => self.exec_search(call).await,
            "read" => self.exec_read(call).await,
            other => ToolOutput::err(
                &call.id,
                format!("unknown action '{other}'. Valid: load, list, search, read"),
            ),
        }
    }
}

impl SkillTool {
    async fn exec_load(&self, call: &ToolCall) -> ToolOutput {
        let command = match call.args.get("name").and_then(|v| v.as_str()) {
            Some(n) => n.to_string(),
            None => return ToolOutput::err(&call.id, "missing 'name' parameter for action=load"),
        };

        let current_skills = self.skills.get();
        let Some(skill) = sven_workspace::resolve_skill_command(&current_skills, &command)
            .and_then(|resolved| current_skills.iter().find(|s| s.command == resolved))
        else {
            return ToolOutput::err(&call.id, not_a_skill(&current_skills, &command));
        };

        let mut bundled_files = bundled_files_of(skill);
        let unlisted = bundled_files.len().saturating_sub(MAX_BUNDLED_FILES);
        bundled_files.truncate(MAX_BUNDLED_FILES);

        let files_block = if bundled_files.is_empty() {
            String::new()
        } else {
            let list = bundled_files
                .iter()
                .map(|p| format!("<file>{p}</file>"))
                .collect::<Vec<_>>()
                .join("\n");
            let unlisted = if unlisted > 0 {
                format!(
                    "\n<!-- {unlisted} more files are not listed; skill(action=read, name=<command>, \
                     path=<file>) reads any file of the skill by its path. -->"
                )
            } else {
                String::new()
            };
            format!(
                "\n\n<skill_files>\n\
                 <!-- Call skill(action=read, name=<command>, path=<file>) to read one. -->\n\
                 {list}{unlisted}\n</skill_files>"
            )
        };

        let location = if self.hide_locations || skill.is_held() {
            String::new()
        } else {
            format!(
                "\n\nBase directory: {}\n\
                 Its files' paths below are relative to it.",
                skill.skill_dir.display()
            )
        };
        let loaded = match skill.load() {
            Some(loaded) => loaded,
            None => {
                return ToolOutput::err(
                    &call.id,
                    format!(
                        "failed to load skill \"{command}\" (file may be missing, \
                         unreadable, oversized, or have invalid frontmatter)"
                    ),
                );
            }
        };
        // The revision the model is given is part of the configuration the
        // run happened under; the trajectory names it.
        sven_tool_api::call_records::record_skill_load(atif::SkillLoad {
            call_id: String::new(),
            command: command.clone(),
            version: skill.version.clone(),
            origin: trajectory_origin(skill.origin),
            skill_md_sha256: loaded.skill_md_sha256,
        });
        let content = loaded.body.trim_end().to_string();
        let sub_skills_hint = build_sub_skills_hint(skill, &current_skills);

        ToolOutput::ok(
            &call.id,
            format!(
                "<skill_content command=\"{command}\" name=\"{name}\">\n\
                 # Skill: {name}\n\n\
                 {content}\
                 {location}\
                 {files_block}\
                 {sub_skills_hint}\n\
                 </skill_content>",
                name = skill.name
            ),
        )
    }

    /// One of a skill's bundled files, by its path relative to the skill:
    /// only a file `load` lists for it, and only while it is still inside
    /// the skill's directory once links are followed. A refusal never says
    /// where anything is.
    async fn exec_read(&self, call: &ToolCall) -> ToolOutput {
        let (Some(command), Some(wanted)) = (
            call.args.get("name").and_then(|v| v.as_str()),
            call.args.get("path").and_then(|v| v.as_str()),
        ) else {
            return ToolOutput::err(&call.id, "action=read needs 'name' and 'path'");
        };
        let current_skills = self.skills.get();
        let Some(skill) = sven_workspace::resolve_skill_command(&current_skills, command)
            .and_then(|resolved| current_skills.iter().find(|s| s.command == resolved))
        else {
            return ToolOutput::err(&call.id, not_a_skill(&current_skills, command));
        };
        let wanted = wanted.trim_start_matches("./");
        if !bundled_files_of(skill).iter().any(|file| file == wanted) {
            return ToolOutput::err(
                &call.id,
                format!("\"{wanted}\" is not one of the files of skill \"{command}\"; load it to see them"),
            );
        }
        if let Some(bytes) = skill.read_held(wanted) {
            return if bytes.len() as u64 > MAX_READ_BYTES {
                ToolOutput::err(
                    &call.id,
                    format!("\"{wanted}\" is larger than {} KiB", MAX_READ_BYTES / 1024),
                )
            } else {
                match std::str::from_utf8(bytes) {
                    Ok(text) => ToolOutput::ok(&call.id, text.to_string()),
                    Err(_) => ToolOutput::err(&call.id, format!("\"{wanted}\" is not text")),
                }
            };
        }
        if skill.is_held() {
            return ToolOutput::err(&call.id, format!("\"{wanted}\" cannot be read"));
        }
        let path = skill.skill_dir.join(wanted);
        let inside = match (path.canonicalize(), skill.skill_dir.canonicalize()) {
            (Ok(file), Ok(root)) => file.starts_with(&root).then_some(file),
            _ => None,
        };
        let Some(file) = inside else {
            return ToolOutput::err(&call.id, format!("\"{wanted}\" cannot be read"));
        };
        let read = std::fs::File::open(&file).and_then(|f| {
            use std::io::Read;
            let mut bytes = Vec::new();
            f.take(MAX_READ_BYTES + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        });
        match read {
            Ok(bytes) if bytes.len() as u64 > MAX_READ_BYTES => ToolOutput::err(
                &call.id,
                format!("\"{wanted}\" is larger than {} KiB", MAX_READ_BYTES / 1024),
            ),
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => ToolOutput::ok(&call.id, text),
                Err(_) => ToolOutput::err(&call.id, format!("\"{wanted}\" is not text")),
            },
            Err(_) => ToolOutput::err(&call.id, format!("\"{wanted}\" cannot be read")),
        }
    }

    async fn exec_search(&self, call: &ToolCall) -> ToolOutput {
        let query = call
            .args
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let Some(query) = query else {
            return ToolOutput::err(&call.id, "missing 'query' parameter for action=search");
        };
        let skills = self.skills.get();
        ToolOutput::ok(
            &call.id,
            crate::skill_search::search(&*self.ranker, &skills, query).await,
        )
    }

    async fn exec_list(&self, call: &ToolCall) -> ToolOutput {
        let regex_str = call
            .args
            .get("regex")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let compiled_re = if regex_str.is_empty() {
            None
        } else {
            match Regex::new(regex_str) {
                Ok(re) => Some(re),
                Err(e) => {
                    return ToolOutput::err(&call.id, format!("invalid regex '{regex_str}': {e}"))
                }
            }
        };

        let current_skills = self.skills.get();
        let matches: Vec<&SkillInfo> = current_skills
            .iter()
            .filter(|s| match &compiled_re {
                None => true,
                Some(re) => {
                    re.is_match(&s.command) || re.is_match(&s.name) || re.is_match(&s.description)
                }
            })
            .collect();

        if matches.is_empty() {
            let msg = if regex_str.is_empty() {
                "(no skills available)".to_string()
            } else {
                format!("(no skills matched regex '{regex_str}')")
            };
            return ToolOutput::ok(&call.id, msg);
        }

        let lines: Vec<String> = matches
            .iter()
            .map(|s| {
                let one_liner = s.description.lines().next().unwrap_or("").trim();
                format!(
                    "  <skill command=\"{}\" name=\"{}\">{}</skill>",
                    s.command, s.name, one_liner
                )
            })
            .collect();

        ToolOutput::ok(
            &call.id,
            format!(
                "<skills count=\"{}\">\n{}\n</skills>",
                matches.len(),
                lines.join("\n")
            ),
        )
    }
}

// ── File collection helpers ───────────────────────────────────────────────────

/// A skill's bundled files, sorted, each by its path relative to the skill
/// (`/`-separated), leaving out SKILL.md and the sub-skills' own directories.
fn bundled_files_of(skill: &SkillInfo) -> Vec<String> {
    if let Some(held) = &skill.held {
        return held.bundled();
    }
    let mut found = Vec::new();
    collect_files_recursive(&skill.skill_dir, &mut found, &skill.skill_md_path, true);
    let mut relative: Vec<String> = found
        .iter()
        .filter_map(|path| path.strip_prefix(&skill.skill_dir).ok())
        .map(|path| {
            path.components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    relative.sort();
    relative
}

/// Recursively collect file paths under `dir`, excluding `exclude_file`.
fn collect_files_recursive(
    dir: &std::path::Path,
    out: &mut Vec<std::path::PathBuf>,
    exclude_file: &std::path::Path,
    skip_skill_subdirs: bool,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == exclude_file {
            continue;
        }
        if path.is_dir() {
            if skip_skill_subdirs && path.join("SKILL.md").exists() {
                continue;
            }
            collect_files_recursive(&path, out, exclude_file, skip_skill_subdirs);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// The answer to a `name` that is no skill's: the nearest few skills, and
/// where a tool's name goes instead, since tools and skills share prefixes.
fn not_a_skill(skills: &[sven_workspace::SkillInfo], name: &str) -> String {
    let nearest = crate::skill_search::nearest(skills, name);
    let nearest = if nearest.is_empty() {
        format!(
            "There are {} skills; action=\"search\" finds one.",
            skills.len()
        )
    } else {
        format!(
            "Nearest skills: {}. action=\"search\" finds others.",
            nearest.join(", ")
        )
    };
    format!(
        "\"{name}\" is not a skill. {nearest} If it is a tool, load it with \
         tools(action=\"load\", names=[\"{name}\"]) and then call it."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use sven_tool_api::tool::ToolCall;
    use sven_workspace::{SharedSkills, SkillInfo};

    fn make_skill(command: &str, description: &str, content: &str) -> SkillInfo {
        let name = command.rsplit('/').next().unwrap_or(command).to_string();
        let skill_dir = PathBuf::from(format!("skills/{command}"));
        SkillInfo {
            command: command.to_string(),
            name,
            description: description.to_string(),
            version: None,
            skill_md_path: skill_dir.join("SKILL.md"),
            skill_dir,
            content: content.to_string(),
            sven_meta: None,
            origin: sven_workspace::SkillOrigin::Project,
            held: None,
        }
    }

    /// Create a SkillInfo with a real SKILL.md on disk (in a temp dir).
    /// Returns (SkillInfo, _guard) - keep the guard for the test duration.
    fn make_skill_on_disk(
        command: &str,
        description: &str,
        body: &str,
        tmp: &tempfile::TempDir,
    ) -> SkillInfo {
        let rel: PathBuf = command.split('/').collect();
        let skill_dir = tmp.path().join(rel);
        fs::create_dir_all(&skill_dir).unwrap();
        let skill_md = skill_dir.join("SKILL.md");
        let frontmatter = format!("---\ndescription: |\n  {description}\n---\n\n{body}");
        fs::write(&skill_md, frontmatter).unwrap();
        let name = command.rsplit('/').next().unwrap_or(command).to_string();
        SkillInfo {
            command: command.to_string(),
            name,
            description: description.to_string(),
            version: None,
            skill_md_path: skill_md,
            skill_dir,
            content: body.to_string(),
            sven_meta: None,
            origin: sven_workspace::SkillOrigin::Project,
            held: None,
        }
    }

    fn make_tool(skills: Vec<SkillInfo>) -> SkillTool {
        SkillTool::new(SharedSkills::new(skills))
    }

    fn load_call(command: &str) -> ToolCall {
        ToolCall {
            id: "t1".into(),
            name: "skill".into(),
            args: json!({ "action": "load", "name": command }),
        }
    }

    fn list_call(regex: Option<&str>) -> ToolCall {
        let args = match regex {
            Some(r) => json!({ "action": "list", "regex": r }),
            None => json!({ "action": "list" }),
        };
        ToolCall {
            id: "t2".into(),
            name: "skill".into(),
            args,
        }
    }

    /// A skill held in memory (a built-in, a loop's own) loads and reads from
    /// its bytes, names no directory, and no path leaves it (SL-SPEC-011
    /// LSK-9).
    #[tokio::test]
    async fn a_held_skill_loads_and_reads_from_its_bytes_only() {
        use std::collections::BTreeMap;
        use std::sync::Arc;
        let files: BTreeMap<String, Arc<[u8]>> = [
            (
                "zephyr/SKILL.md",
                "---\ndescription: Zephyr\n---\nZephyr body",
            ),
            ("zephyr/references/west.md", "west notes"),
        ]
        .into_iter()
        .map(|(p, c)| (p.to_string(), Arc::from(c.as_bytes())))
        .collect();
        let (skills, _) = sven_workspace::held_skills(
            &files,
            SkillOrigin::Builtin,
            std::path::Path::new("builtin:"),
        );
        let tool = make_tool(skills);
        let out = tool.execute(&load_call("zephyr")).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("Zephyr body"));
        assert!(out.content.contains("references/west.md"));
        assert!(!out.content.contains("Base directory"));
        let read = tool
            .execute(&read_call("zephyr", "references/west.md"))
            .await;
        assert_eq!(read.content, "west notes");
        let escape = tool
            .execute(&read_call("zephyr", "../zephyr/SKILL.md"))
            .await;
        assert!(escape.is_error);
    }

    // ── load action ──────────────────────────────────────────────────────────

    #[tokio::test]
    async fn load_existing_skill_returns_content() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make_skill_on_disk(
            "git-workflow",
            "Git helper.",
            "## Steps\n\n1. Run git status.",
            &tmp,
        );
        let tool = make_tool(vec![skill]);
        let out = tool.execute(&load_call("git-workflow")).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("## Steps"));
        assert!(out.content.contains("Base directory:"));
        assert!(out.content.contains("command=\"git-workflow\""));
    }

    /// A skill with a reference, as a served skill arrives on a host.
    fn skill_with_reference(tmp: &tempfile::TempDir) -> SkillInfo {
        let skill = make_skill_on_disk("case-manager", "Cases.", "## Cases", tmp);
        fs::create_dir_all(skill.skill_dir.join("references")).unwrap();
        fs::write(skill.skill_dir.join("references/guide.md"), "the guide").unwrap();
        skill
    }

    fn read_call(command: &str, path: &str) -> ToolCall {
        ToolCall {
            id: "t3".into(),
            name: "skill".into(),
            args: json!({ "action": "read", "name": command, "path": path }),
        }
    }

    #[tokio::test]
    async fn load_names_bundled_files_relative_to_the_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = make_tool(vec![skill_with_reference(&tmp)]);
        let out = tool.execute(&load_call("case-manager")).await;
        assert!(
            out.content.contains("<file>references/guide.md</file>"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_search_that_matched_more_skills_than_it_shows_says_so_and_how_to_see_them() {
        let skills: Vec<SkillInfo> = (0..12)
            .map(|n| {
                make_skill(
                    &format!("deploy-{n}"),
                    "Deploy the service to staging",
                    "body",
                )
            })
            .collect();
        let out = make_tool(skills)
            .execute(&ToolCall {
                id: "s".into(),
                name: "skill".into(),
                args: json!({ "action": "search", "query": "deploy staging" }),
            })
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains("count=\"8\" of=\"12\""),
            "{}",
            out.content
        );
        assert!(
            out.content
                .contains("4 more skills matched and are not shown")
                && out.content.contains("skill(action=\"list\")"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn load_says_how_many_bundled_files_it_does_not_list() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_with_reference(&tmp);
        for n in 0..(MAX_BUNDLED_FILES + 5) {
            fs::write(
                skill.skill_dir.join(format!("references/part{n:03}.md")),
                "x",
            )
            .unwrap();
        }
        let out = make_tool(vec![skill])
            .execute(&load_call("case-manager"))
            .await;
        assert!(
            out.content.contains("6 more files are not listed")
                && out.content.contains("skill(action=read"),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_host_hiding_locations_says_nowhere_where_a_skill_is() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_with_reference(&tmp);
        let tool = make_tool(vec![skill]).hiding_locations(true);
        let root = tmp.path().display().to_string();
        let calls = [
            load_call("case-manager"),
            read_call("case-manager", "references/guide.md"),
            read_call("case-manager", "references/missing.md"),
            read_call("case-manager", "../../etc/passwd"),
            list_call(None),
        ];
        for call in calls {
            let out = tool.execute(&call).await;
            assert!(
                !out.content.contains(&root),
                "{} leaks {root}: {}",
                call.args,
                out.content
            );
            assert!(!out.content.contains("Base directory"), "{}", out.content);
        }
    }

    #[tokio::test]
    async fn read_returns_a_bundled_file_and_nothing_outside_the_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = skill_with_reference(&tmp);
        let outside = tmp.path().join("other-account.txt");
        fs::write(&outside, "someone else's").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, skill.skill_dir.join("references/link.md")).unwrap();
        let tool = make_tool(vec![skill]);

        let out = tool
            .execute(&read_call("case-manager", "references/guide.md"))
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(out.content, "the guide");
        for path in [
            "../other-account.txt",
            "references/../../other-account.txt",
            "/etc/passwd",
            "SKILL.md",
        ] {
            let out = tool.execute(&read_call("case-manager", path)).await;
            assert!(out.is_error, "{path} was read: {}", out.content);
        }
        #[cfg(unix)]
        {
            let out = tool
                .execute(&read_call("case-manager", "references/link.md"))
                .await;
            assert!(
                out.is_error && !out.content.contains("someone else's"),
                "{}",
                out.content
            );
        }
    }

    #[tokio::test]
    async fn load_nested_skill_by_command_path() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make_skill_on_disk("sven/plan", "Planning phase.", "## Plan", &tmp);
        let tool = make_tool(vec![skill]);
        let out = tool.execute(&load_call("sven/plan")).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("command=\"sven/plan\""));
        assert!(out.content.contains("## Plan"));
    }

    #[tokio::test]
    async fn load_missing_skill_returns_error() {
        let tool = make_tool(vec![make_skill("git-workflow", "Git helper.", "body")]);
        let out = tool.execute(&load_call("nonexistent")).await;
        assert!(out.is_error);
        assert!(out.content.contains("is not a skill"));
        assert!(out.content.contains("git-workflow"));
    }

    #[tokio::test]
    async fn load_missing_name_param_returns_error() {
        let tool = make_tool(vec![make_skill("git-workflow", "Git.", "body")]);
        let call = ToolCall {
            id: "t2".into(),
            name: "skill".into(),
            args: json!({ "action": "load" }),
        };
        let out = tool.execute(&call).await;
        assert!(out.is_error);
        assert!(out.content.contains("missing 'name'"));
    }

    #[tokio::test]
    async fn load_parent_shows_hint_for_direct_children() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = make_skill_on_disk(
            "sven",
            "Top-level orchestrator.",
            "## Sven Workflow\n\nFor planning call skill(load, 'sven/plan').",
            &tmp,
        );
        let child = make_skill_on_disk(
            "sven/plan",
            "Planning step - call this when planning.",
            "## Planning detail - this body must NOT appear in parent load.",
            &tmp,
        );
        let tool = make_tool(vec![parent, child]);

        let out = tool.execute(&load_call("sven")).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("Sven Workflow"));
        assert!(out.content.contains("sven/plan"), "child command in hint");
        assert!(
            !out.content
                .contains("Planning detail - this body must NOT appear"),
            "child body must not be embedded"
        );
    }

    #[tokio::test]
    async fn load_skill_content_ends_with_close_tag() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make_skill_on_disk("my-skill", "Desc.", "Content here.", &tmp);
        let tool = make_tool(vec![skill]);
        let out = tool.execute(&load_call("my-skill")).await;
        assert!(!out.is_error);
        assert!(out.content.contains("</skill_content>"));
    }

    // ── list action ──────────────────────────────────────────────────────────

    #[tokio::test]
    async fn list_all_skills() {
        let tool = make_tool(vec![
            make_skill("git-workflow", "Git helper.", "body"),
            make_skill("rust-expert", "Rust coding.", "body"),
        ]);
        let out = tool.execute(&list_call(None)).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("git-workflow"));
        assert!(out.content.contains("rust-expert"));
    }

    #[tokio::test]
    async fn list_with_regex_filters() {
        let tool = make_tool(vec![
            make_skill("git-workflow", "Git helper.", "body"),
            make_skill("rust-expert", "Rust coding.", "body"),
        ]);
        let out = tool.execute(&list_call(Some("rust"))).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("rust-expert"));
        assert!(!out.content.contains("git-workflow"));
    }

    #[tokio::test]
    async fn list_regex_matches_description() {
        let tool = make_tool(vec![
            make_skill("git-workflow", "Git branching and commit helper.", "body"),
            make_skill("rust-expert", "Rust coding expert.", "body"),
        ]);
        let out = tool.execute(&list_call(Some("commit"))).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("git-workflow"));
        assert!(!out.content.contains("rust-expert"));
    }

    #[tokio::test]
    async fn list_no_match_returns_message() {
        let tool = make_tool(vec![make_skill("git-workflow", "Git helper.", "body")]);
        let out = tool.execute(&list_call(Some("zzznomatch"))).await;
        assert!(!out.is_error);
        assert!(out.content.contains("no skills matched"));
    }

    #[tokio::test]
    async fn list_invalid_regex_is_error() {
        let tool = make_tool(vec![make_skill("git-workflow", "Git.", "body")]);
        let out = tool.execute(&list_call(Some("[invalid"))).await;
        assert!(out.is_error);
        assert!(out.content.contains("invalid regex"));
    }

    #[tokio::test]
    async fn list_shows_every_skill() {
        let tool = make_tool(vec![
            make_skill("public", "Public skill.", "body"),
            make_skill("private", "Private skill.", "body"),
        ]);
        let out = tool.execute(&list_call(None)).await;
        assert!(!out.is_error);
        assert!(out.content.contains("public"));
        assert!(out.content.contains("private"));
    }

    #[tokio::test]
    async fn list_empty_store_returns_message() {
        let tool = make_tool(vec![]);
        let out = tool.execute(&list_call(None)).await;
        assert!(!out.is_error);
        assert!(out.content.contains("no skills available"));
    }

    // ── description tests ────────────────────────────────────────────────────

    /// The system prompt already lists the skills; repeating them in the tool
    /// definition would charge for the list twice on every request.
    #[test]
    fn description_points_at_the_system_prompt_instead_of_listing_skills() {
        let tool = make_tool(vec![make_skill("sven/plan", "Plan phase.", "body")]);
        let desc = tool.description();
        assert!(
            !desc.contains("sven/plan") && !desc.contains("Plan phase."),
            "{desc}"
        );
        assert!(desc.contains("<available_skills>"), "{desc}");
    }
}
