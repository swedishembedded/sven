// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

//! Discovery of command files: the `commands/` directories of every
//! configuration directory, and the system roots.

use std::collections::HashMap;
use std::path::Path;

use tracing::warn;

use crate::skill_origin::{origin_of_dir, walk_base, SkillOrigin, CONFIG_DIRS};
use crate::skills::{
    build_sorted_search_dirs, enumerate_md_files_recursive, parse_skill_file, system_roots,
    SkillInfo, MAX_SKILL_FILE_BYTES,
};

/// Try to load one command markdown file.
///
/// Returns `None` when the file is oversized, unreadable, or produces no
/// usable content.
fn try_load_command(
    md_path: &Path,
    command: &str,
    (source, origin): (&str, SkillOrigin),
) -> Option<SkillInfo> {
    let size = md_path.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_SKILL_FILE_BYTES {
        warn!(
            source,
            path = %md_path.display(),
            size,
            max = MAX_SKILL_FILE_BYTES,
            "skipping oversized command file"
        );
        return None;
    }

    let raw = match std::fs::read_to_string(md_path) {
        Ok(s) => s,
        Err(e) => {
            warn!(source, path = %md_path.display(), error = %e, "failed to read command file");
            return None;
        }
    };

    let parsed = match parse_skill_file(&raw) {
        Some(p) => p,
        None => {
            warn!(source, path = %md_path.display(), "could not extract content from command file - skipping");
            return None;
        }
    };

    let name = parsed
        .name
        .unwrap_or_else(|| command.rsplit('/').next().unwrap_or(command).to_string());

    Some(SkillInfo {
        command: command.to_string(),
        name,
        description: parsed.description,
        version: parsed.version,
        skill_md_path: md_path.to_path_buf(),
        skill_dir: md_path.parent().unwrap_or(md_path).to_path_buf(),
        content: parsed.body,
        sven_meta: parsed.sven_meta,
        held: None,
        origin,
    })
}

/// Scan one commands root directory and return all valid commands found within
/// it (including those nested at any depth).
/// One command file as a command of `origin`.
pub(crate) fn load_command_file(
    path: &Path,
    command: &str,
    origin: SkillOrigin,
) -> Option<SkillInfo> {
    let source = path.to_string_lossy().into_owned();
    try_load_command(path, command, (&source, origin))
}

fn scan_commands_dir(dir: &Path, source: &str, origin: SkillOrigin) -> Vec<SkillInfo> {
    enumerate_md_files_recursive(dir, dir)
        .into_iter()
        .filter_map(|(key, path)| try_load_command(&path, &key, (source, origin)))
        .collect()
}

/// Discover user-invocable commands from the standard `commands/` directories.
///
/// Uses the same ancestor-walk strategy as [`discover_skills`](crate::discover_skills) but scans
/// `commands/` subdirectories instead of `skills/`.  Each `.md` file found
/// inside a `commands/` directory becomes one slash command whose name is the
/// file path relative to the commands root with the `.md` extension removed.
/// Hyphens in filenames are preserved (`review-code.md` → `/review-code`),
/// matching the Cursor commands convention.
///
/// Scanned config directories (lowest to highest precedence within a level):
///
/// ```text
/// <dir>/.agents/commands/
/// <dir>/.claude/commands/
/// <dir>/.codex/commands/
/// <dir>/.cursor/commands/   ← primary Cursor location
/// <dir>/.sven/commands/     ← highest precedence
/// ```
///
/// Example layout:
/// ```text
/// .cursor/commands/
/// ├── implement.md           → slash command `/implement`
/// ├── review-code.md         → slash command `/review-code`
/// └── sven/
///     ├── plan.md            → slash command `/sven/plan`
///     └── task-makefile.md   → slash command `/sven/task-makefile`
/// ```
///
/// Discovery priority mirrors skill discovery: entries closer to the project
/// root override those from parent directories.
#[must_use]
pub fn discover_commands(project_root: Option<&Path>) -> Vec<SkillInfo> {
    discover_commands_anchored(project_root, sven_roots::home_dir().as_deref(), true)
}

/// [`discover_commands`] with every root given: the home directory, and the
/// system roots (`/usr/share/sven/commands`, ...) only when `include_system`
/// is set (SL-SPEC-011 DSC-1).
#[must_use]
pub fn discover_commands_anchored(
    project_root: Option<&Path>,
    home: Option<&Path>,
    include_system: bool,
) -> Vec<SkillInfo> {
    let mut map: HashMap<String, SkillInfo> = HashMap::new();
    if include_system {
        for root in system_roots("commands") {
            let label = root.to_string_lossy().into_owned();
            for cmd in scan_commands_dir(&root, &label, SkillOrigin::System) {
                map.insert(cmd.command.clone(), cmd);
            }
        }
    }
    let base = walk_base(project_root);
    for dir in &build_sorted_search_dirs(project_root, home) {
        let origin = origin_of_dir(dir, &base, home);
        let label = dir.to_string_lossy();
        for config in CONFIG_DIRS {
            let source = format!("{label}/{config}");
            for cmd in scan_commands_dir(&dir.join(config).join("commands"), &source, origin) {
                map.insert(cmd.command.clone(), cmd);
            }
        }
    }

    let mut result: Vec<SkillInfo> = map.into_values().collect();
    result.sort_by(|a, b| a.command.cmp(&b.command));
    result
}
