// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Resolution: candidates and the facts of a session in, one generation out.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::names::{namespace_of, qualified_name};
use crate::rank::rank;
use crate::types::{Candidate, Entry, EntryId, Generation, Kind, Move, Needs, Origin, Readiness};

/// Every kind of effect, by the snake-case name of its `ToolCapability`.
pub const ALL_EFFECTS: [&str; 9] = [
    "read_file",
    "write_file",
    "delete_file",
    "execute_shell",
    "network_access",
    "git_operation",
    "run_verifier",
    "control_device",
    "spawn_child",
];

/// The effects a hosted conversation allows: it reads what it is given,
/// reaches the public web and starts subagents; it has no shell and writes
/// no files of its own.
pub const HOSTED_EFFECTS: [&str; 3] = ["read_file", "network_access", "spawn_child"];

/// What the session can do, as the host knows it. A need that the facts
/// cannot answer is not met (`None` means "cannot say").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// Kinds of effect the session may use (`ToolCapability` names).
    pub effects: BTreeSet<String>,
    /// Kinds of effect that wait for a person's approval.
    pub ask_effects: BTreeSet<String>,
    /// Tools that are callable.
    pub tools: BTreeSet<String>,
    /// Programs found on the path and executable.
    pub bins: BTreeSet<String>,
    /// Environment variables that are set and not empty.
    pub env: BTreeSet<String>,
    /// Tools the connected services offer; `None` when nothing can say.
    pub connector_tools: Option<BTreeSet<String>>,
    /// Features of the model; `None` when unknown.
    pub model: Option<BTreeSet<String>>,
    /// The target is a hosted sandbox: no shell, no programs of its own.
    pub hosted: bool,
    /// A remote client drives the session (not the terminal itself).
    pub remote: bool,
    /// The session is signed in to a service.
    pub signed_in: bool,
}

/// Resolve `candidates` against `facts` into generation `number`.
#[must_use]
pub fn resolve(candidates: Vec<Candidate>, facts: &Facts, number: u64) -> Generation {
    let mut entries: Vec<Entry> = candidates.into_iter().map(|c| entry(c, facts)).collect();
    drop_repeated_ids(&mut entries);

    // References are checked in dependency order: an agent refers to
    // skills; a command refers to skills, agents and loops.
    for kind in [Kind::Agent, Kind::Command] {
        let resolved: Vec<(usize, Readiness, Needs)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == kind && e.readiness.can_run())
            .filter_map(|(i, e)| check_references(e, &entries).map(|(r, n)| (i, r, n)))
            .collect();
        for (i, readiness, needs) in resolved {
            entries[i].needs.extend(&needs);
            if !readiness.can_run() {
                if let Readiness::Unavailable { reason, .. } = &readiness {
                    entries[i].refusals.push(reason.clone());
                }
                entries[i].readiness = readiness;
            }
        }
    }

    assign_bare_names(&mut entries);
    Generation { number, entries }
}

/// The entries of `kind` a reference names, best first: an exact id,
/// qualified name, path or name first, then the fuzzy match of the query on
/// name, path and description. Hidden entries are never found.
#[must_use]
pub fn search<'g>(generation: &'g Generation, kind: Kind, query: &str) -> Vec<&'g Entry> {
    search_in(&generation.entries, kind, query)
}

fn search_in<'g>(entries: &'g [Entry], kind: Kind, query: &str) -> Vec<&'g Entry> {
    let query = query.trim();
    let visible: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.kind == kind && !e.readiness.is_hidden())
        .collect();
    let exact: Vec<&Entry> = visible
        .iter()
        .copied()
        .filter(|e| {
            e.id.as_str() == query || e.qualified == query || e.path == query || e.name == query
        })
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    // A description is matched word by word: every word must match the
    // entry's text somewhere, so "code review procedure" finds a skill named
    // `review` described as "procedure for a code review".
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut ranked: Vec<(usize, &Entry)> = Vec::new();
    for e in visible {
        let text = format!("{} {} {}", e.name, e.path, e.description).to_lowercase();
        let single = rank(query, vec![()], |_| vec![e.name.clone(), e.path.clone()]);
        let score = if let Some(r) = single.first() {
            r.score.saturating_add(1000)
        } else if !words.is_empty() && words.iter().all(|w| text.contains(w.as_str())) {
            words.len()
        } else {
            continue;
        };
        ranked.push((score, e));
    }
    // Ready entries first, then the best score; stable among equals.
    ranked.sort_by(|a, b| {
        b.1.readiness
            .can_run()
            .cmp(&a.1.readiness.can_run())
            .then(b.0.cmp(&a.0))
    });
    ranked.into_iter().map(|(_, e)| e).collect()
}

fn entry(c: Candidate, facts: &Facts) -> Entry {
    let namespace = namespace_of(c.origin, c.namespace.as_deref());
    let qualified = qualified_name(&namespace, &c.path);
    let id = match c.origin {
        // Two services can serve the same path: the namespace keeps them
        // apart.
        Origin::Served => EntryId::new(c.kind, c.origin, &qualified),
        _ => EntryId::new(c.kind, c.origin, &c.path),
    };
    let readiness = readiness_of(&c, facts);
    let mut refusals = c.refusals;
    if let Readiness::Unavailable { reason, .. } = &readiness {
        if !refusals.contains(reason) {
            refusals.push(reason.clone());
        }
    }
    Entry {
        id,
        kind: c.kind,
        origin: c.origin,
        namespace,
        path: c.path,
        qualified,
        bare: false,
        name: c.name,
        description: c.description,
        outcome: c.outcome,
        revision: c.revision,
        needs: c.needs,
        references: c.references,
        arguments: c.arguments,
        runs_remotely: c.runs_remotely,
        relevant: c.relevant,
        depth: c.depth,
        readiness,
        refusals,
    }
}

fn unavailable(reason: impl Into<String>, mv: Option<Move>) -> Readiness {
    Readiness::Unavailable {
        reason: reason.into(),
        r#move: mv,
    }
}

fn readiness_of(c: &Candidate, facts: &Facts) -> Readiness {
    if c.origin == Origin::Proposed {
        return Readiness::Hidden;
    }
    if let Some(first) = c.refusals.first() {
        return unavailable(first.clone(), None);
    }
    if c.kind == Kind::Command && facts.remote && !c.runs_remotely {
        return unavailable(
            "needs the terminal it was started in",
            Some(Move::ContinueOnYourComputer),
        );
    }
    if let Some(r) = unmet(&c.needs, facts) {
        return r;
    }
    if c.arguments.iter().any(|a| a.required) {
        return Readiness::NeedsInput;
    }
    if c.needs
        .effects
        .iter()
        .any(|e| facts.ask_effects.contains(e))
    {
        return Readiness::Review;
    }
    Readiness::Ready
}

/// The first need `facts` do not meet, as an unavailable readiness.
fn unmet(needs: &Needs, facts: &Facts) -> Option<Readiness> {
    let to_cloud = || facts.hosted.then_some(Move::MoveToCloudEnvironment);
    if let Some(e) = needs.effects.iter().find(|e| !facts.effects.contains(*e)) {
        let reason = if facts.hosted {
            format!("needs {e}, which a hosted conversation does not allow")
        } else {
            format!("needs {e}, which this session does not allow")
        };
        return Some(unavailable(reason, to_cloud()));
    }
    if let Some(t) = needs.tools.iter().find(|t| !facts.tools.contains(*t)) {
        return Some(unavailable(format!("needs the tool {t}"), to_cloud()));
    }
    if let Some(b) = needs.bins.iter().find(|b| !facts.bins.contains(*b)) {
        let mv = to_cloud().or_else(|| Some(Move::Install { program: b.clone() }));
        return Some(unavailable(format!("needs the program {b}"), mv));
    }
    if let Some(v) = needs.env.iter().find(|v| !facts.env.contains(*v)) {
        return Some(unavailable(
            format!("needs the environment variable {v}"),
            Some(Move::SetVariable { name: v.clone() }),
        ));
    }
    if !needs.connector_tools.is_empty() {
        match &facts.connector_tools {
            None if !facts.signed_in => {
                return Some(unavailable(
                    "needs a connected service; this session is not signed in",
                    Some(Move::SignIn),
                ))
            }
            None => {
                return Some(unavailable(
                    "needs tools of a connected service, and no service can say which it offers",
                    None,
                ))
            }
            Some(offered) => {
                if let Some(t) = needs.connector_tools.iter().find(|t| !offered.contains(*t)) {
                    let connector = t.split("__").next().unwrap_or(t).to_string();
                    return Some(unavailable(
                        format!("needs the connector tool {t}"),
                        Some(Move::Connect { connector }),
                    ));
                }
            }
        }
    }
    if !needs.model.is_empty() {
        let missing = match &facts.model {
            None => needs.model.first(),
            Some(have) => needs.model.iter().find(|f| !have.contains(*f)),
        };
        if let Some(f) = missing {
            return Some(unavailable(
                format!("needs a model with {f}"),
                Some(Move::ChooseAnotherModel),
            ));
        }
    }
    None
}

/// Check what an entry refers to. Returns `None` when it refers to
/// nothing; otherwise its readiness after the references, and the needs of
/// what they found.
fn check_references(e: &Entry, entries: &[Entry]) -> Option<(Readiness, Needs)> {
    if e.references.is_empty() {
        return None;
    }
    let mut needs = Needs::default();
    let groups = [
        (Kind::Skill, &e.references.skills, "skill"),
        (Kind::Agent, &e.references.agents, "agent"),
        (Kind::Loop, &e.references.loops, "loop"),
    ];
    for (kind, refs, word) in groups {
        for reference in refs {
            let found = search_in(entries, kind, reference);
            match found.first() {
                Some(best) if best.readiness.can_run() => needs.extend(&best.needs),
                Some(best) => {
                    let (reason, mv) = match &best.readiness {
                        Readiness::Unavailable { reason, r#move } => {
                            (reason.clone(), r#move.clone())
                        }
                        _ => ("is not available".to_string(), None),
                    };
                    return Some((
                        unavailable(format!("its {word} {} {reason}", best.qualified), mv),
                        needs,
                    ));
                }
                None => {
                    return Some((
                        unavailable(format!("no {word} here matches \"{reference}\""), None),
                        needs,
                    ))
                }
            }
        }
    }
    Some((e.readiness.clone(), needs))
}

/// Two candidates with one id: the first is kept, the later one is
/// refused with the reason.
fn drop_repeated_ids(entries: &mut [Entry]) {
    let mut seen = BTreeSet::new();
    for e in entries.iter_mut() {
        if !seen.insert(e.id.clone()) && !e.readiness.is_hidden() {
            let reason = format!("repeats {}", e.id);
            e.refusals.push(reason.clone());
            e.readiness = unavailable(reason, None);
        }
    }
}

/// The bare path of a command goes to the narrowest scope: the latest
/// [`Origin`] in precedence order, then the deepest directory. Served
/// commands never take a bare name a local command holds; they hold one only
/// when no local command and no other namespace has it.
fn assign_bare_names(entries: &mut [Entry]) {
    let mut by_path: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, e) in entries.iter().enumerate() {
        if e.kind == Kind::Command && !e.readiness.is_hidden() {
            by_path.entry(e.path.clone()).or_default().push(i);
        }
    }
    for indexes in by_path.values() {
        let local: Vec<usize> = indexes
            .iter()
            .copied()
            .filter(|&i| entries[i].origin != Origin::Served)
            .collect();
        let pool = if local.is_empty() {
            if indexes.len() == 1 {
                indexes.clone()
            } else {
                continue;
            }
        } else {
            local
        };
        let winner = pool
            .iter()
            .copied()
            .max_by(|&a, &b| {
                let (ea, eb) = (&entries[a], &entries[b]);
                ea.origin
                    .cmp(&eb.origin)
                    .then(ea.depth.cmp(&eb.depth))
                    .then(b.cmp(&a))
            })
            .expect("pool is not empty");
        entries[winner].bare = true;
    }
}
