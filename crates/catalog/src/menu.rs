// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The command menu: what every surface draws when a person types `/`.

use serde::{Deserialize, Serialize};

use crate::names::split_qualified;
use crate::rank::rank;
use crate::types::{Argument, Entry, EntryId, Generation, Kind, Origin, Readiness};

/// One line of the command menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuLine {
    pub id: EntryId,
    /// `namespace:path`, what the line shows.
    pub qualified: String,
    pub namespace: String,
    pub path: String,
    /// `/path` alone reaches it.
    pub bare: bool,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub origin: Origin,
    pub revision: String,
    pub arguments: Vec<Argument>,
    /// Ranked higher: its activation matches, or a project signal points
    /// to it.
    #[serde(default)]
    pub relevant: bool,
    /// Ready, needs input, review, or unavailable with its reason and move
    /// (shown greyed).
    pub readiness: Readiness,
    /// For an unavailable command, what a person reads: its reason, and the
    /// move that would make it run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl MenuLine {
    fn of(e: &Entry) -> Self {
        Self {
            id: e.id.clone(),
            qualified: e.qualified.clone(),
            namespace: e.namespace.clone(),
            path: e.path.clone(),
            bare: e.bare,
            description: e.description.clone(),
            outcome: e.outcome.clone(),
            origin: e.origin,
            revision: e.revision.clone(),
            arguments: e.arguments.clone(),
            relevant: e.relevant,
            readiness: e.readiness.clone(),
            hint: match &e.readiness {
                Readiness::Unavailable { reason, r#move } => Some(match r#move {
                    Some(mv) => format!("Not available here: {reason}. {}.", mv.sentence()),
                    None => format!("Not available here: {reason}."),
                }),
                _ => None,
            },
        }
    }
}

/// The command menu for `query` (what follows `/`, perhaps `namespace:` and
/// a path). Commands that can run come before unavailable ones; among
/// those, `recent` (most recent first), then relevant ones, then the rest in
/// path order; then the fuzzy rank on the path, the qualified name and the
/// description. Hidden commands are never listed. Every other command is
/// reachable by typing: the menu has no limit, a surface pages.
#[must_use]
pub fn menu(generation: &Generation, query: &str, recent: &[EntryId]) -> Vec<MenuLine> {
    let lines = generation
        .of_kind(Kind::Command)
        .map(MenuLine::of)
        .collect();
    order(lines, query, recent)
}

/// The menu order of `lines` a client already holds (pages of a host's
/// catalog), for `query`: the same order [`menu`] gives, so the terminal,
/// the browser and the editor rank alike (SL-SPEC-011 D-24).
#[must_use]
pub fn rank_menu(lines: Vec<MenuLine>, query: &str, recent: &[EntryId]) -> Vec<MenuLine> {
    order(lines, query, recent)
}

fn order(mut lines: Vec<MenuLine>, query: &str, recent: &[EntryId]) -> Vec<MenuLine> {
    let (namespace, path) = split_qualified(query);
    lines.retain(|l| !l.readiness.is_hidden() && namespace.is_none_or(|ns| l.namespace == ns));
    let recency = |l: &MenuLine| {
        recent
            .iter()
            .position(|id| id == &l.id)
            .unwrap_or(usize::MAX)
    };
    lines.sort_by(|a, b| {
        b.readiness
            .can_run()
            .cmp(&a.readiness.can_run())
            .then(recency(a).cmp(&recency(b)))
            .then(b.relevant.cmp(&a.relevant))
            .then(a.path.cmp(&b.path))
            .then(a.qualified.cmp(&b.qualified))
    });
    rank(path, lines, |l| {
        vec![
            l.path.clone(),
            l.qualified.clone(),
            format!(
                "{} {}",
                l.description,
                l.outcome.clone().unwrap_or_default()
            ),
        ]
    })
    .into_iter()
    .map(|r| r.item)
    .collect()
}
