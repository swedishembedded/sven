// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use async_trait::async_trait;
use serde_json::{json, Value};

use sven_hsm::ToolCapability;

use sven_tool_api::params::{opt_bool, opt_str, opt_u64, require_str};
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{OutputCategory, Tool, ToolCall, ToolDisplay, ToolOutput};
use sven_tool_api::{no_match_hint, PathScope};

mod search;

/// The `grep` tool. Its paths resolve through the [`PathScope`] it is built
/// with; [`Default`] is unconfined.
#[derive(Clone, Debug, Default)]
pub struct GrepTool {
    scope: PathScope,
}

impl GrepTool {
    /// Resolves its paths through `scope`.
    #[must_use]
    pub fn new(scope: PathScope) -> Self {
        Self { scope }
    }
}

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn summary(&self) -> &str {
        "Search file contents by regular expression."
    }

    fn description(&self) -> &str {
        "Search file contents by regex. Escape literal braces as \\{\\}.\n\
         include is a file-name glob such as '*.rs' or '**/*.{ts,tsx}'.\n\
         To locate something start with output_mode=files_with_matches: one line per\n\
         file instead of one per match; then read only the relevant ranges of those files."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Regular expression"
                },
                "path": {
                    "type": "string",
                    "description": "File or directory (default: cwd)"
                },
                "include": {
                    "type": "string",
                    "description": "File-name glob filter"
                },
                "whole_project": {
                    "type": "boolean",
                    "description": "Skip .git, target, node_modules, dist, __pycache__ and *.lock (default false)"
                },
                "case_sensitive": {
                    "type": "boolean",
                    "description": "Case-sensitive (default true)"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum matches (default 100)"
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["content", "files_with_matches", "count"],
                    "description": "content (default) prints file:line:col:text"
                },
                "context_lines": {
                    "type": "integer",
                    "description": "Lines around each match, content mode (default 0)"
                }
            },
            "required": ["pattern"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn output_category(&self) -> OutputCategory {
        OutputCategory::MatchList
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let pattern = match require_str(call, "pattern") {
            Ok(p) => p.to_string(),
            Err(e) => return e,
        };
        let path = opt_str(call, "path").unwrap_or(".").to_string();
        let include = opt_str(call, "include").map(str::to_string);
        let whole_project = opt_bool(call, "whole_project").unwrap_or(false);
        let case_sensitive = opt_bool(call, "case_sensitive").unwrap_or(true);
        let limit = opt_u64(call, "limit").unwrap_or(100) as usize;
        let context_lines = opt_u64(call, "context_lines").unwrap_or(0) as usize;
        let mode = match search::Mode::parse(opt_str(call, "output_mode").unwrap_or("content")) {
            Ok(mode) => mode,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        // Confined, the search runs from the root on the path relative to it,
        // so matches are reported the way the agent names files.
        let (search_path, workdir) = match self.scope.root() {
            None => (path.clone(), None),
            Some(root) => {
                let resolved = match self.scope.resolve_for(call, &path) {
                    Ok(p) => p,
                    Err(refused) => return refused,
                };
                let relative = resolved.strip_prefix(root).unwrap_or(&resolved);
                let relative = if relative.as_os_str().is_empty() {
                    ".".to_string()
                } else {
                    relative.to_string_lossy().into_owned()
                };
                (relative, Some(root))
            }
        };

        let hint_root = workdir.map_or_else(
            || std::path::PathBuf::from(&search_path),
            |root| root.join(&search_path),
        );
        let query = search::Query {
            pattern,
            case_sensitive,
            include,
            whole_project,
            mode,
            context_lines,
            limit,
        };
        let cwd = workdir.map(std::path::Path::to_path_buf);
        // The search runs on a blocking thread, which dropping this future
        // does not stop; the guard raises its stop when the call is dropped
        // (the watchdog, a cancelled turn), and the search ends within one
        // read.
        let stop = search::Stop::default();
        let _stop_on_drop = stop.on_drop();
        let searched = tokio::task::spawn_blocking(move || {
            search::search(cwd.as_deref(), &search_path, &query, &stop)
        })
        .await;
        let found = match searched {
            Ok(Ok(found)) => found,
            Ok(Err(search::Failed::Invalid(e))) => {
                return ToolOutput::err(&call.id, format!("grep error: {e}"))
            }
            Ok(Err(search::Failed::Stopped)) => {
                return ToolOutput::err(&call.id, "grep stopped before it finished")
            }
            Err(e) => return ToolOutput::err(&call.id, format!("grep failed: {e}")),
        };
        if found.lines.is_empty() {
            // Say what was searched, and name what is there, so the model is
            // not left at a bare "(no matches)" to repeat (see `no_match_hint`).
            let hint = tokio::task::spawn_blocking(move || no_match_hint(&hint_root))
                .await
                .unwrap_or_default();
            return ToolOutput::ok(
                &call.id,
                format!("(no matches) [{}]{hint}", scope_note(&found)),
            );
        }
        let mut output = found.lines.join("\n");
        if found.more > 0 {
            output.push_str(&format!(
                "\n...[{} more matches not shown - narrow with path= or include= to see all results]",
                found.more
            ));
        }
        ToolOutput::ok(&call.id, output)
    }
}

/// What a search looked at: files searched, binary and unreadable ones
/// skipped, and that ignored and hidden paths were left out.
fn scope_note(found: &search::Found) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut note = plural(found.files_searched, "file searched", "files searched");
    if found.binary_skipped > 0 {
        note.push_str(&format!(
            ", {}",
            plural(
                found.binary_skipped,
                "binary file skipped",
                "binary files skipped"
            )
        ));
    }
    if found.unreadable > 0 {
        note.push_str(&format!(
            ", {}",
            plural(found.unreadable, "path unreadable", "paths unreadable")
        ));
    }
    note.push_str("; ignored and hidden paths are not searched");
    note
}

impl ToolDisplay for GrepTool {
    fn display_name(&self) -> &str {
        "Grep"
    }
    fn icon(&self) -> &str {
        "🔍"
    }
    fn category(&self) -> &str {
        "search"
    }
    fn collapsed_summary(&self, args: &serde_json::Value) -> String {
        sven_tool_api::tool_summary::tool_smart_summary("grep", args)
    }
}

#[cfg(test)]
mod tests;
