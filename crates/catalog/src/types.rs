// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The values of the catalog: what discovery gives it and what resolution
//! returns.

use serde::{Deserialize, Serialize};

/// The kind of an entry. Only commands are selected by a person; skills,
/// agents and loops are found and started by the conversation agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Command,
    Skill,
    Agent,
    Loop,
}

impl Kind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Skill => "skill",
            Self::Agent => "agent",
            Self::Loop => "loop",
        }
    }
}

/// Where a definition comes from. The order of the variants is the order of
/// precedence for a bare command name, widest first: a later variant wins
/// over an earlier one (`Project` over `Home` over `Builtin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Served by the service the session is signed in to (an MCP prompt or
    /// skill). Always keeps its namespace.
    Served,
    /// Carried in the sven binary.
    Builtin,
    /// A system directory (`/usr/share/sven/...`).
    System,
    /// The person's home directory.
    Home,
    /// A directory above the project (or the repositories under a cloud
    /// workspace root).
    Ancestor,
    /// The project's own configuration directories.
    Project,
    /// A loop package's own definition, held for that run only.
    Package,
    /// Defined by the conversation agent in this session.
    Session,
    /// Proposed by an agent and not yet activated.
    Proposed,
}

impl Origin {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Served => "served",
            Self::Builtin => "builtin",
            Self::System => "system",
            Self::Home => "home",
            Self::Ancestor => "ancestor",
            Self::Project => "project",
            Self::Package => "package",
            Self::Session => "session",
            Self::Proposed => "proposed",
        }
    }
}

/// The stable identity of a definition: `<kind>:<origin>:<path>`. Never a
/// display name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(pub String);

impl EntryId {
    #[must_use]
    pub fn new(kind: Kind, origin: Origin, path: &str) -> Self {
        Self(format!("{}:{}:{path}", kind.as_str(), origin.as_str()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for EntryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What an entry requires to run. Every list is a set of names; an empty
/// list asks for nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Needs {
    /// Kinds of effect, by their `ToolCapability` names (`read_file`,
    /// `write_file`, `execute_shell`, `network_access`, ...).
    pub effects: Vec<String>,
    /// Tools that must be callable.
    pub tools: Vec<String>,
    /// Programs that must be on the path and executable.
    pub bins: Vec<String>,
    /// Environment variables that must be set and not empty.
    pub env: Vec<String>,
    /// Tools of connected services that must be offered.
    pub connector_tools: Vec<String>,
    /// Features the model must have (`tools`, `vision`, ...).
    pub model: Vec<String>,
}

impl Needs {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.effects.is_empty()
            && self.tools.is_empty()
            && self.bins.is_empty()
            && self.env.is_empty()
            && self.connector_tools.is_empty()
            && self.model.is_empty()
    }

    /// The union of `self` and `other`, without repeats.
    pub fn extend(&mut self, other: &Needs) {
        fn merge(into: &mut Vec<String>, from: &[String]) {
            for item in from {
                if !into.contains(item) {
                    into.push(item.clone());
                }
            }
        }
        merge(&mut self.effects, &other.effects);
        merge(&mut self.tools, &other.tools);
        merge(&mut self.bins, &other.bins);
        merge(&mut self.env, &other.env);
        merge(&mut self.connector_tools, &other.connector_tools);
        merge(&mut self.model, &other.model);
    }
}

/// What a command (or an agent) refers to: an entry id, a name or a
/// description that the agent's own search resolves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct References {
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub loops: Vec<String>,
}

impl References {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.agents.is_empty() && self.loops.is_empty()
    }
}

/// How a surface asks for one argument of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgumentKind {
    Text,
    Path,
    Attachment,
    Choice,
}

/// One typed argument of a command. Free text after the command stays the
/// normal input; arguments are optional structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Argument {
    pub name: String,
    pub kind: ArgumentKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// One definition as discovery or the host found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub kind: Kind,
    pub origin: Origin,
    /// The path inside its namespace, `/`-separated (`zephyr/build`).
    pub path: String,
    /// The namespace of a served definition (a connector handle or an app
    /// id). Local origins have a fixed namespace ([`crate::namespace_of`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    pub description: String,
    /// The result the entry produces, in a person's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The sha256 of the definition and the files it references.
    pub revision: String,
    #[serde(default)]
    pub needs: Needs,
    #[serde(default)]
    pub references: References,
    #[serde(default)]
    pub arguments: Vec<Argument>,
    /// A command a remote host can carry out. Local file commands can; a
    /// built-in that needs a terminal cannot.
    #[serde(default = "yes")]
    pub runs_remotely: bool,
    /// The depth of the directory it was found in; deeper wins within one
    /// origin.
    #[serde(default)]
    pub depth: usize,
    /// Reasons discovery refused it (a parse error, a file too large, both
    /// `requires_bins` and `needs.bins` set, ...). A refused candidate is
    /// unavailable and its reasons are shown by diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<String>,
    /// Ranked higher: its activation matches the session, or a project
    /// signal points to it.
    #[serde(default)]
    pub relevant: bool,
}

fn yes() -> bool {
    true
}

/// The action that would make an unavailable entry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Move {
    /// Continue in a cloud environment, which has a shell and tools.
    MoveToCloudEnvironment,
    /// Continue on the person's own computer.
    ContinueOnYourComputer,
    SignIn,
    Connect {
        connector: String,
    },
    Install {
        program: String,
    },
    SetVariable {
        name: String,
    },
    UpdateSven,
    ChooseAnotherModel,
}

impl Move {
    /// The sentence a person reads for the move, the same in every client.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::MoveToCloudEnvironment => "Move this conversation to a cloud environment".into(),
            Self::ContinueOnYourComputer => "Continue on your computer".into(),
            Self::SignIn => "Sign in with `sven auth login`".into(),
            Self::Connect { connector } => format!("Connect {connector}"),
            Self::Install { program } => format!("Install {program}"),
            Self::SetVariable { name } => format!("Set the environment variable {name}"),
            Self::UpdateSven => "Update sven".into(),
            Self::ChooseAnotherModel => "Choose another model".into(),
        }
    }
}

/// The result of resolution for one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    /// Can run; a required argument has no value yet.
    NeedsInput,
    /// Can run; one of its effects waits for a person's approval.
    Review,
    /// Cannot run here. Shown greyed (commands) with the reason and the move.
    Unavailable {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r#move: Option<Move>,
    },
    /// Not listed, not counted, not searchable.
    Hidden,
}

impl Readiness {
    /// The entry can be started now (perhaps after input or review).
    #[must_use]
    pub fn can_run(&self) -> bool {
        matches!(self, Self::Ready | Self::NeedsInput | Self::Review)
    }

    #[must_use]
    pub fn is_hidden(&self) -> bool {
        matches!(self, Self::Hidden)
    }
}

/// One resolved entry of a generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: EntryId,
    pub kind: Kind,
    pub origin: Origin,
    pub namespace: String,
    pub path: String,
    /// `namespace:path`.
    pub qualified: String,
    /// This entry holds the bare path (`/review` reaches it).
    pub bare: bool,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub revision: String,
    pub needs: Needs,
    pub references: References,
    pub arguments: Vec<Argument>,
    pub runs_remotely: bool,
    pub relevant: bool,
    /// The depth of the directory it was found in (for names only).
    #[serde(default, skip_serializing)]
    pub depth: usize,
    pub readiness: Readiness,
    /// Every reason the entry was refused, for diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<String>,
}

/// One immutable result of resolution, numbered. A newer generation
/// replaces an older one; nothing is admitted against an older number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub number: u64,
    pub entries: Vec<Entry>,
}

impl Generation {
    /// The entry with this id, hidden ones included.
    #[must_use]
    pub fn get(&self, id: &EntryId) -> Option<&Entry> {
        self.entries.iter().find(|e| &e.id == id)
    }

    /// The entries of one kind that are not hidden.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |e| e.kind == kind && !e.readiness.is_hidden())
    }

    /// The entry of `kind` a person or an agent names: by id, by qualified
    /// name, by bare path, or by display name when that is unique.
    #[must_use]
    pub fn find(&self, kind: Kind, name: &str) -> Option<&Entry> {
        let name = name.trim().trim_start_matches('/');
        let visible = || self.of_kind(kind);
        visible()
            .find(|e| e.id.as_str() == name || e.qualified == name)
            .or_else(|| visible().find(|e| e.bare && e.path == name))
            .or_else(|| {
                let mut by_name = visible().filter(|e| e.name == name || e.path == name);
                let first = by_name.next()?;
                by_name.next().is_none().then_some(first)
            })
    }
}
