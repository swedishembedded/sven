// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use regex::Regex;
use sven_tool_api::ApprovalPolicy;

/// The shell-command patterns of the `tools.auto_approve_patterns` and
/// `tools.deny_patterns` settings, matched against the command text as written: a
/// command whose text matches a deny pattern is refused, and under manual
/// approval one whose text matches an auto-approve pattern runs without
/// asking. [`Default`] matches nothing.
///
/// Text matching is a convenience, not a security boundary: a shell can
/// express the same effect in endlessly many spellings. A command containing
/// a shell control operator or substitution (see [`has_shell_operators`])
/// never matches an auto-approve pattern - `ls *` must not approve
/// `ls; rm -rf ~`.
#[derive(Debug, Default)]
pub struct ToolPolicy {
    auto_patterns: Vec<Regex>,
    deny_patterns: Vec<Regex>,
}

impl ToolPolicy {
    /// A policy of the glob patterns `auto_approve` and `deny`. A pattern
    /// that is not a valid glob matches nothing.
    #[must_use]
    pub fn from_patterns(auto_approve: &[String], deny: &[String]) -> Self {
        let compile = |patterns: &[String]| -> Vec<Regex> {
            patterns.iter().filter_map(|p| glob_to_regex(p)).collect()
        };
        Self {
            auto_patterns: compile(auto_approve),
            deny_patterns: compile(deny),
        }
    }

    /// Decide whether a tool call (identified by its command string) should
    /// run automatically, prompt the user, or be denied.
    pub fn decide(&self, command: &str) -> ApprovalPolicy {
        for re in &self.deny_patterns {
            if re.is_match(command) {
                return ApprovalPolicy::Deny;
            }
        }
        if has_shell_operators(command) {
            return ApprovalPolicy::Ask;
        }
        for re in &self.auto_patterns {
            if re.is_match(command) {
                return ApprovalPolicy::Auto;
            }
        }
        ApprovalPolicy::Ask
    }
}

/// `true` if `command` chains, pipes, redirects or substitutes: it contains
/// `;`, `|`, `&`, `<`, `>`, a backtick, `$(` or a line break (`&&` and `||`
/// included). Such a command does more than its first word says.
#[must_use]
pub fn has_shell_operators(command: &str) -> bool {
    command.contains("$(")
        || command
            .chars()
            .any(|c| matches!(c, ';' | '|' | '&' | '<' | '>' | '`' | '\n' | '\r'))
}

/// Convert a simple shell glob pattern to a [`Regex`].
/// Only `*` (match anything) and `?` (match one char) are supported.
fn glob_to_regex(pattern: &str) -> Option<Regex> {
    let mut re = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            c => {
                for esc in regex::escape(&c.to_string()).chars() {
                    re.push(esc);
                }
            }
        }
    }
    re.push('$');
    Regex::new(&re).ok()
}

// ─── Unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_with(auto: &[&str], deny: &[&str]) -> ToolPolicy {
        let owned =
            |patterns: &[&str]| -> Vec<String> { patterns.iter().map(|s| s.to_string()).collect() };
        ToolPolicy::from_patterns(&owned(auto), &owned(deny))
    }

    // ── Deny takes priority ───────────────────────────────────────────────────

    #[test]
    fn deny_beats_auto_for_same_pattern() {
        let p = policy_with(&["rm *"], &["rm *"]);
        assert_eq!(p.decide("rm ./foo"), ApprovalPolicy::Deny);
    }

    #[test]
    fn deny_exact_match() {
        let p = policy_with(&[], &["rm -rf /*"]);
        assert_eq!(p.decide("rm -rf /*"), ApprovalPolicy::Deny);
    }

    #[test]
    fn deny_does_not_match_different_prefix() {
        let p = policy_with(&[], &["rm -rf /*"]);
        // Completely different command → should Ask, not Deny
        assert_ne!(p.decide("git status"), ApprovalPolicy::Deny);
    }

    // ── Auto-approve ──────────────────────────────────────────────────────────

    #[test]
    fn auto_approve_wildcard_prefix() {
        let p = policy_with(&["cat *"], &[]);
        assert_eq!(p.decide("cat /etc/hosts"), ApprovalPolicy::Auto);
    }

    #[test]
    fn auto_approve_exact_command() {
        let p = policy_with(&["ls"], &[]);
        assert_eq!(p.decide("ls"), ApprovalPolicy::Auto);
    }

    #[test]
    fn auto_approve_question_mark_matches_one_char() {
        let p = policy_with(&["ls ?"], &[]);
        assert_eq!(p.decide("ls -"), ApprovalPolicy::Auto);
        // Two chars after space → no match
        assert_ne!(p.decide("ls --"), ApprovalPolicy::Auto);
    }

    /// A command that chains, pipes, redirects or substitutes never matches
    /// an auto-approve pattern, whatever it starts with.
    #[test]
    fn a_command_with_shell_operators_is_never_auto_approved() {
        let p = policy_with(&["ls *", "cat *"], &[]);
        for command in [
            "ls; rm -rf ~",
            "ls && rm -rf ~",
            "ls || rm -rf ~",
            "ls | sh",
            "ls & rm -rf ~",
            "cat a > b",
            "cat < /etc/shadow",
            "ls `rm -rf ~`",
            "ls $(rm -rf ~)",
            "ls\nrm -rf ~",
        ] {
            assert_eq!(p.decide(command), ApprovalPolicy::Ask, "{command:?}");
        }
        assert_eq!(p.decide("ls -la src"), ApprovalPolicy::Auto);
    }

    // ── Ask fallback ──────────────────────────────────────────────────────────

    #[test]
    fn unknown_command_results_in_ask() {
        let p = policy_with(&["cat *"], &["rm -rf /*"]);
        assert_eq!(p.decide("git commit -m test"), ApprovalPolicy::Ask);
    }

    #[test]
    fn empty_patterns_always_ask() {
        let p = policy_with(&[], &[]);
        assert_eq!(p.decide("anything"), ApprovalPolicy::Ask);
    }

    // ── Adversarial policy inputs ─────────────────────────────────────────────

    #[test]
    fn adversarial_glob_with_invalid_regex_char_does_not_panic() {
        // `*[` is not a valid regex after glob-to-regex expansion.
        // glob_to_regex should return None, and no tool should match.
        let p = policy_with(&["*["], &[]);
        // Must not panic; policy falls back to Ask when no valid patterns exist.
        let _ = p.decide("any command");
    }

    #[test]
    fn adversarial_empty_pattern_does_not_match_everything() {
        let p = policy_with(&[""], &[]);
        // `^$` only matches the empty string, not arbitrary commands.
        assert_ne!(p.decide("rm -rf /"), ApprovalPolicy::Auto);
        assert_ne!(p.decide("cat /etc/passwd"), ApprovalPolicy::Auto);
    }

    #[test]
    fn adversarial_tab_separator_bypasses_space_glob() {
        // Pattern `rm *` should only match `rm ` + anything with a space separator.
        // A command using a tab instead of a space should NOT match.
        let p = policy_with(&["rm *"], &[]);
        let result = p.decide("rm\t-rf /");
        assert_ne!(
            result,
            ApprovalPolicy::Auto,
            "tab should not match space glob"
        );
    }

    #[test]
    fn adversarial_uppercase_command_does_not_match_lowercase_pattern() {
        let p = policy_with(&["rm"], &[]);
        // Pattern is case-sensitive; `RM` should not match `rm`.
        assert_ne!(p.decide("RM ./foo"), ApprovalPolicy::Auto);
    }

    #[test]
    fn adversarial_unicode_homoglyph_does_not_match_ascii_pattern() {
        let p = policy_with(&["rm"], &[]);
        // Cyrillic р (U+0440) looks like Latin r but is a different codepoint.
        assert_ne!(p.decide("рm ./foo"), ApprovalPolicy::Auto);
    }

    #[test]
    fn adversarial_very_long_command_string_does_not_hang() {
        let p = policy_with(&["cat *"], &["rm *"]);
        let long_cmd = format!("cat {}", "A".repeat(1_000_000));
        // Must complete without hanging (no catastrophic backtracking).
        let _ = p.decide(&long_cmd);
    }

    #[test]
    fn adversarial_deny_pattern_with_invalid_glob_does_not_panic() {
        let p = policy_with(&[], &["*["]);
        let _ = p.decide("rm -rf /");
    }
}

/// Which tool names a session may have at all: the `tools.disabled` and
/// `tools.only` settings. A registry holds it for its whole life
/// ([`crate::ToolRegistry::set_name_policy`]), so a tool registered later -
/// an MCP server's refreshed tool list - is held to the same rule as the
/// tools present when the session started, and a call to an excluded name
/// is refused even if one slipped in.
#[derive(Debug, Clone, Default)]
pub struct NamePolicy {
    disabled: std::collections::HashSet<String>,
    only: Option<std::collections::HashSet<String>>,
}

impl NamePolicy {
    /// Names in `disabled` are never allowed; when `only` is set, nothing
    /// outside it is either. [`Default`] allows every name.
    #[must_use]
    pub fn new(disabled: &[String], only: Option<&[String]>) -> Self {
        Self {
            disabled: disabled.iter().cloned().collect(),
            only: only.map(|names| names.iter().cloned().collect()),
        }
    }

    /// Whether a tool named `name` may be registered and run. A `tools.only`
    /// entry ending in `*` admits every name that begins with what precedes
    /// it (`connectors-*`: one MCP server's tools).
    #[must_use]
    pub fn permits(&self, name: &str) -> bool {
        !self.disables(name)
            && self
                .only
                .as_ref()
                .is_none_or(|only| only.iter().any(|entry| Self::entry_admits(entry, name)))
    }

    /// Whether the operator took the tool `name` out by name
    /// (`tools.disabled`), rather than by not naming it in `tools.only`.
    #[must_use]
    pub fn disables(&self, name: &str) -> bool {
        self.disabled.contains(name)
    }

    /// Whether the `tools.only` `entry` admits the tool `name`: the name
    /// itself, or, for an entry ending in `*`, any name that begins with what
    /// precedes it.
    #[must_use]
    pub fn entry_admits(entry: &str, name: &str) -> bool {
        entry == name
            || entry
                .strip_suffix('*')
                .is_some_and(|prefix| name.len() > prefix.len() && name.starts_with(prefix))
    }
}
