// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Parsing of a `SKILL.md` file into its frontmatter fields and body.

use serde::{Deserialize, Serialize};

use crate::activation::Activation;

/// Sven-specific metadata block parsed from the `sven:` key in frontmatter.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SvenSkillMeta {
    /// Always include this skill's metadata in the system prompt, regardless
    /// of token budget or availability checks.
    #[serde(default)]
    pub always: bool,

    /// Names of binaries that must exist (`which <bin>`) for this skill to be
    /// included.  If any binary is absent the skill is silently skipped.
    #[serde(default)]
    pub requires_bins: Vec<String>,

    /// Names of environment variables that must be set for this skill to be
    /// included.  If any variable is unset the skill is silently skipped.
    #[serde(default)]
    pub requires_env: Vec<String>,

    /// When the skill applies to a session. Absent means always. Unknown keys
    /// and an empty block are rejected: the skill is not loaded.
    #[serde(default)]
    pub activation: Option<Activation>,

    /// What the definition needs to run (SL-SPEC-011 SKL-2). Unknown keys
    /// refuse the file: an older sven must not run what it cannot check.
    #[serde(default)]
    pub needs: Option<sven_catalog::Needs>,

    /// What a command or an agent refers to: skills, agents and loops by id
    /// or by description (SL-SPEC-011 CMD-2).
    #[serde(default)]
    pub references: Option<sven_catalog::References>,

    /// The typed arguments of a command (SL-SPEC-011 CMD-1).
    #[serde(default)]
    pub arguments: Vec<sven_catalog::Argument>,

    /// The result the definition produces, in a person's words.
    #[serde(default)]
    pub outcome: Option<String>,

    /// A loop package offers this skill beyond its own runs: a service may
    /// serve it to the people who have the package (SL-SPEC-011 D-20).
    /// Without it a package's skill is the loop's own.
    #[serde(default)]
    pub shared: bool,
}

impl SvenSkillMeta {
    /// The needs of the definition: `needs`, plus the older
    /// `requires_bins` and `requires_env`, which mean the same as
    /// `needs.bins` and `needs.env`.
    #[must_use]
    pub fn all_needs(&self) -> sven_catalog::Needs {
        let mut needs = self.needs.clone().unwrap_or_default();
        needs.extend(&sven_catalog::Needs {
            bins: self.requires_bins.clone(),
            env: self.requires_env.clone(),
            ..sven_catalog::Needs::default()
        });
        needs
    }

    /// Why the block is refused, when it sets both forms of one need.
    #[must_use]
    pub fn conflict(&self) -> Option<String> {
        let needs = self.needs.as_ref()?;
        if !self.requires_bins.is_empty() && !needs.bins.is_empty() {
            return Some("sets both requires_bins and needs.bins".to_string());
        }
        if !self.requires_env.is_empty() && !needs.env.is_empty() {
            return Some("sets both requires_env and needs.env".to_string());
        }
        None
    }
}

#[derive(Debug, Deserialize)]
struct RawFrontmatter {
    /// Optional display name; falls back to the directory name when omitted.
    #[serde(default)]
    name: Option<String>,
    description: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    sven: Option<SvenSkillMeta>,
}

// ── Parsing ───────────────────────────────────────────────────────────────────

/// Parsed frontmatter fields plus the SKILL.md body.
pub struct ParsedSkill {
    /// Optional display name from frontmatter.
    pub name: Option<String>,
    pub description: String,
    pub version: Option<String>,
    pub sven_meta: Option<SvenSkillMeta>,
    /// Everything after the closing `---` fence, with leading whitespace trimmed.
    pub body: String,
}

/// Parse a raw SKILL.md string into its frontmatter fields and body.
///
/// The `description` field is required.  The `name` field is optional; callers
/// should fall back to the directory name when it is absent.
///
/// Returns `None` when the frontmatter is missing, malformed, or lacks a
/// non-empty `description`.
#[must_use]
pub fn parse_skill_file(raw: &str) -> Option<ParsedSkill> {
    parse_skill_frontmatter(raw).ok()
}

/// [`parse_skill_file`] with the reason a file is refused: the YAML error
/// names the offending key, for example an unknown `activation` key.
///
/// # Errors
///
/// Returns the reason when the frontmatter is missing, malformed, lacks a
/// non-empty `description` or carries an invalid `activation` block.
pub fn parse_skill_frontmatter(raw: &str) -> Result<ParsedSkill, String> {
    let rest = raw.trim_start_matches('\n');

    // ── Frontmatter path ─────────────────────────────────────────────────────
    if let Some(after_open) = rest.strip_prefix("---") {
        let close = after_open
            .find("\n---")
            .ok_or("the frontmatter fence is not closed")?;
        let yaml_block = &after_open[..close];
        // Body starts after "\n---" (4 bytes). Strip one leading newline if present.
        let body = after_open[close + 4..].trim_start_matches('\n').to_string();

        let fm: RawFrontmatter = serde_yaml::from_str(yaml_block).map_err(|e| e.to_string())?;

        if fm.description.trim().is_empty() {
            return Err("the description is empty".to_string());
        }
        if let Some(activation) = fm.sven.as_ref().and_then(|m| m.activation.as_ref()) {
            activation.validate()?;
        }
        if let Some(conflict) = fm.sven.as_ref().and_then(SvenSkillMeta::conflict) {
            return Err(conflict);
        }

        return Ok(ParsedSkill {
            name: fm.name.filter(|n| !n.trim().is_empty()),
            description: fm.description,
            version: fm.version,
            sven_meta: fm.sven,
            body,
        });
    }

    // ── Frontmatter-free path ─────────────────────────────────────────────────
    // A SKILL.md with no `---` fence is accepted as a plain-markdown skill.
    // The description is synthesised from the first non-empty, non-heading line
    // (or from the text of the first `# Heading` if no plain line comes first).
    // The entire file becomes the body.
    if rest.trim().is_empty() {
        return Err("the file is empty".to_string());
    }

    let description = rest
        .lines()
        .find_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            // Strip a leading `#` heading marker so "# Sven" → "Sven".
            let text = line.trim_start_matches('#').trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        })
        .unwrap_or_else(|| "Skill".to_string());

    Ok(ParsedSkill {
        name: None,
        description,
        version: None,
        sven_meta: None,
        body: rest.to_string(),
    })
}
