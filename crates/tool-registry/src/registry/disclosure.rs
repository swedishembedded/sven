// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small for its clients. If your team needs expertise in deferred tool
// disclosure for agents then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Deferred tool disclosure: which tool definitions a model request carries.
//!
//! With [`Disclosure::Full`] a request carries the definition of every tool
//! the mode offers. With [`Disclosure::Deferred`] it carries the definitions
//! of the [`CORE_TOOLS`] and of the tools the session has loaded; every other
//! tool is known to the model by its one-line [`ToolDescriptor`] only, until
//! the model loads it through the [`DISCOVERY_TOOL`].
//!
//! Loading is activation, not proxying. A loaded tool's definition joins the
//! list of the requests that follow and the model calls the tool directly, so
//! the call is an ordinary typed effect under the tool's own capability,
//! permission policy and approval semantics. Nothing here executes a tool.
//!
//! The set of loaded tools is session state held by the kernel
//! (`sven_hsm::Context::active_tools`); this module only turns it, together
//! with the registry, into the list a request carries.
//!
//! # Order and the provider's prompt cache
//!
//! A provider reuses its cached prompt prefix only while the tool list it saw
//! last time is a prefix of the new one, and it renders tools ahead of the
//! system prompt and the conversation, so a change in the list rewrites the
//! cache of everything behind it. The list is therefore the core tools in
//! name order, then the loaded tools in the order they were loaded. The set
//! never shrinks and never reorders: loading costs one rewrite, and
//! everything after it is a prefix hit again.
//!
//! A session may name tools to preload ([`ToolRegistry::set_preload`]): they
//! start out loaded, so they lead the loaded tools in the order named, and
//! loading never moves them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, RwLock, Weak};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_hsm::ToolCallId;
use sven_tool_api::mentions::MENTION_BUDGET_BYTES;
use sven_tool_api::{Tool, ToolCall};
use sven_vocab::{AgentMode, ToolSchema};

use super::ToolRegistry;
use crate::descriptor::ToolDescriptor;

/// The name of the tool that searches and loads the tools not yet offered.
pub const DISCOVERY_TOOL: &str = "tools";

/// The tools every task needs, always offered in full under
/// [`Disclosure::Deferred`]: the file, search and shell tools of the coding
/// loop, the todo list, and the discovery tool that reaches everything else.
/// Chosen by measurement: these are the tools that appear in the tool calls of
/// the baseline scenarios (see `docs/internals/token-ledger.md`). `find_file`
/// is not one: in 64 recorded runs of a local 27B model on repair tasks it was
/// called 7 times against 280 file searches through `shell` and `grep`, while
/// its definition cost every request about 230 tokens.
///
/// `skill` is core because the system prompt's skill list and the note on an
/// app a person names both tell the model to load a skill: what a model is
/// told to do must be doable with a tool it can see from its first step, not
/// after a search for the tool that does it.
///
/// An MCP tool is never core, whatever its name.
pub const CORE_TOOLS: &[&str] = &[
    "edit_file",
    "grep",
    "read_file",
    "shell",
    "skill",
    DISCOVERY_TOOL,
    "todo",
    "write_file",
];

/// How much of each tool's definition a model request carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Disclosure {
    /// Every tool the mode offers, in full.
    #[default]
    Full,
    /// The core tools and the loaded tools in full; the rest by summary.
    Deferred,
}

impl Disclosure {
    /// The mode named `name` (`full` or `deferred`), if it is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "full" => Some(Self::Full),
            "deferred" => Some(Self::Deferred),
            _ => None,
        }
    }
}

/// What one model request asks the registry to offer.
#[derive(Clone, Copy, Debug)]
pub struct ToolOffer<'a> {
    /// Tools the requesting state names. When any, exactly these are offered,
    /// in full: a state that names its tools has decided what it needs.
    pub names: &'a [String],
    /// Otherwise, the [`AgentMode`] (by name) whose tools are offered. Empty
    /// offers nothing; an unknown name is `agent`.
    pub all_tools_mode: &'a str,
    /// The tools the session has loaded, in load order.
    pub active: &'a [String],
}

/// The tools a request offers and the ones it kept back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OfferedTools {
    /// The definitions to send, in the order to send them.
    pub schemas: Vec<ToolSchema>,
    /// Tools the mode has but the request does not offer because they are
    /// deferred and not loaded; sorted by name. What becomes of a call to one
    /// of these is the tool executor's to say.
    pub withheld: Vec<String>,
}

/// The definition of `tool` as a model request carries it: its own
/// parameters and the optional intent every call may carry
/// ([`sven_vocab::intent`]), which [`ToolRegistry::execute`] takes off again.
pub(crate) fn schema_of(tool: &dyn Tool, is_mcp: bool) -> ToolSchema {
    ToolSchema {
        name: tool.name().to_string(),
        description: tool.description().to_string(),
        parameters: if tool.offers_intent() {
            with_intent(tool.parameters_schema())
        } else {
            tool.parameters_schema()
        },
        is_mcp,
    }
}

/// `parameters` with the optional intent argument added: only to an object
/// schema, never required, and never over a parameter of that name the tool
/// has itself.
fn with_intent(mut parameters: Value) -> Value {
    use sven_vocab::intent::{INTENT, INTENT_DESCRIPTION};
    let Some(schema) = parameters.as_object_mut() else {
        return parameters;
    };
    if schema.get("type").is_some_and(|t| t != "object") {
        return parameters;
    }
    let properties = schema
        .entry("properties")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if let Some(properties) = properties.as_object_mut() {
        properties.entry(INTENT).or_insert_with(
            || serde_json::json!({ "type": "string", "description": INTENT_DESCRIPTION }),
        );
    }
    parameters
}

/// Whether `tool` has a parameter named like the intent itself, which it then
/// receives as sent.
pub(crate) fn takes_own_intent(tool: &dyn Tool) -> bool {
    tool.parameters_schema()
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key(sven_vocab::intent::INTENT))
}

/// `true` for a tool that is always offered in full under deferral.
fn is_core(tool: &dyn Tool) -> bool {
    !tool.is_mcp() && CORE_TOOLS.contains(&tool.name())
}

/// The registry's tools by name.
pub(crate) type ToolTable = RwLock<HashMap<String, Arc<dyn Tool>>>;

/// The most call ids [`ToolRegistry::hold_back`] remembers; the oldest is
/// forgotten first. A call is taken back within one dispatch, so the bound is
/// only ever reached by calls that never ran (refused or rejected).
const HELD_BACK_CAPACITY: usize = 256;

/// Calls made to tools that were not loaded. Process-local and transient: it
/// carries one decision from the executor that saw the model propose the call
/// to the executor that is about to run it, and is not session state.
#[derive(Default)]
pub(crate) struct HeldBack {
    calls: HashSet<ToolCallId>,
    order: VecDeque<ToolCallId>,
    /// The tools whose definition an answer to a call of the newest reply
    /// already carries.
    defined: HashSet<String>,
}

impl ToolRegistry {
    /// How requests disclose tool definitions.
    #[must_use]
    pub fn disclosure(&self) -> Disclosure {
        self.disclosure
    }

    /// Sets how requests disclose tool definitions. Deferral takes effect
    /// only while the registry holds the [`DISCOVERY_TOOL`]: tools nobody can
    /// load must not be withheld.
    pub fn set_disclosure(&mut self, disclosure: Disclosure) {
        self.disclosure = disclosure;
    }

    /// Has the session start with `names` loaded: offered in full from the
    /// first request, right after the core tools and ahead of every tool the
    /// model loads later, in the order given. Replaces an earlier preload.
    ///
    /// A core tool is already offered and is skipped; a repeated name counts
    /// once. Returns the names that are not registered (never registered, or
    /// removed by the name policy), which are not preloaded: call after the
    /// name policy is set so a disabled tool is among them.
    pub fn set_preload(&self, names: &[String]) -> Vec<String> {
        let mut preload: Vec<String> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for name in names {
            match self.get(name) {
                None if !unknown.contains(name) => unknown.push(name.clone()),
                Some(tool) if !is_core(tool.as_ref()) && !preload.contains(name) => {
                    preload.push(name.clone());
                }
                _ => {}
            }
        }
        if let Ok(mut guard) = self.preloaded.write() {
            *guard = preload;
        }
        unknown
    }

    /// Adds `names` to the tools the session starts with loaded, those that
    /// are registered, not core and not preloaded yet. For tools that join
    /// after the session started (tool servers that load later): the ones
    /// preloaded already stay as they are.
    pub fn add_preload(&self, names: &[String]) {
        let mut preload = self.preloaded();
        for name in names {
            let Some(tool) = self.get(name) else { continue };
            if !is_core(tool.as_ref()) && !preload.contains(name) {
                preload.push(name.clone());
            }
        }
        if let Ok(mut guard) = self.preloaded.write() {
            *guard = preload;
        }
    }

    /// The tools the session starts with loaded, in the order they are
    /// offered in; see [`Self::set_preload`].
    #[must_use]
    pub fn preloaded(&self) -> Vec<String> {
        self.preloaded.read().map(|p| p.clone()).unwrap_or_default()
    }

    /// The deferred tools that start with one of the `prefixes` a person
    /// mentioned and that `all_tools_mode` offers, in the order of the
    /// prefixes: what the executor loads into the session, once, as the tools
    /// there are when the person mentions them. Empty when every tool is
    /// offered anyway.
    ///
    /// An app is loaded whole, by name, while its definitions fit
    /// [`MENTION_BUDGET_BYTES`]: a count cap would drop whichever tools sort
    /// last, which for an app with many tools are as likely as not the ones
    /// its workflows start with. An app over the budget is filled best first
    /// by how well each tool answers `request` (the person's message), then
    /// by name; what does not fit stays one tool search away.
    #[must_use]
    pub fn mention_activations(
        &self,
        prefixes: &[String],
        all_tools_mode: &str,
        request: &str,
    ) -> Vec<String> {
        if prefixes.is_empty()
            || all_tools_mode.is_empty()
            || self.disclosure == Disclosure::Full
            || self.get(DISCOVERY_TOOL).is_none()
        {
            return Vec::new();
        }
        let mode = AgentMode::from_name(all_tools_mode).unwrap_or(AgentMode::Agent);
        let mut deferred: Vec<Arc<dyn Tool>> = tools_in_mode(&self.tools, mode)
            .into_iter()
            .filter(|t| !is_core(t.as_ref()))
            .collect();
        deferred.sort_unstable_by(|a, b| a.name().cmp(b.name()));
        let mut chosen = Vec::new();
        for prefix in prefixes {
            let of_prefix: Vec<&Arc<dyn Tool>> = deferred
                .iter()
                .filter(|t| t.name().starts_with(prefix.as_str()))
                .collect();
            for name in within_budget(&of_prefix, request) {
                if !chosen.contains(&name) {
                    chosen.push(name);
                }
            }
        }
        chosen
    }

    /// The tools, and the definitions, one model request carries.
    ///
    /// Named tools win; else the mode's tools, which under deferral are the
    /// core tools in name order followed by the loaded tools in load order.
    /// A loaded tool is flagged `is_mcp` whatever it is: the flag tells the
    /// provider where the stable part of the list ends, and everything after
    /// the core tools is not stable.
    #[must_use]
    pub fn offer(&self, offer: &ToolOffer<'_>) -> OfferedTools {
        if !offer.names.is_empty() {
            return OfferedTools {
                schemas: self.schemas_for_names(offer.names),
                withheld: Vec::new(),
            };
        }
        if offer.all_tools_mode.is_empty() {
            return OfferedTools::default();
        }
        let mode = AgentMode::from_name(offer.all_tools_mode).unwrap_or(AgentMode::Agent);
        if self.disclosure == Disclosure::Full || self.get(DISCOVERY_TOOL).is_none() {
            return OfferedTools {
                schemas: self.schemas_for_mode(mode),
                withheld: Vec::new(),
            };
        }

        let mut in_mode = tools_in_mode(&self.tools, mode);
        in_mode.sort_by(|a, b| a.name().cmp(b.name()));
        let (core, deferred): (Vec<_>, Vec<_>) = in_mode.iter().partition(|t| is_core(t.as_ref()));

        let mut schemas: Vec<ToolSchema> =
            core.iter().map(|t| schema_of(t.as_ref(), false)).collect();
        let preloaded = self.preloaded();
        let mut loaded = HashSet::new();
        let mut wanted: Vec<&str> = Vec::new();
        for name in preloaded.iter().chain(offer.active) {
            if deferred.iter().any(|t| t.name() == name) && loaded.insert(name.as_str()) {
                wanted.push(name);
            }
        }
        for name in self.in_offered_order(&wanted) {
            if let Some(tool) = deferred.iter().find(|t| t.name() == name) {
                schemas.push(schema_of(tool.as_ref(), true));
            }
        }
        let withheld = deferred
            .iter()
            .map(|t| t.name().to_string())
            .filter(|name| !loaded.contains(name.as_str()))
            .collect();
        OfferedTools { schemas, withheld }
    }

    /// `wanted` in the order the tools were first offered, the ones never
    /// offered before after them in the order given, and remembers that order.
    ///
    /// A tool that joins after the first request (a late server's tool, or a
    /// preload added once the servers answered) goes to the end of what is
    /// offered, never between tools the provider's prompt cache already holds.
    fn in_offered_order<'a>(&self, wanted: &[&'a str]) -> Vec<&'a str> {
        let mut order = self
            .offered_order
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ordered: Vec<&'a str> = order
            .iter()
            .filter_map(|known| wanted.iter().copied().find(|name| *name == known.as_str()))
            .collect();
        for name in wanted {
            if !order.iter().any(|known| known == name) {
                order.push((*name).to_string());
                ordered.push(name);
            }
        }
        ordered
    }

    /// The definitions a model turn is offered: [`Self::offer`] without the
    /// tools it withheld.
    ///
    /// The one place the precedence lives (a machine's named tools, else the
    /// mode's tools, else none), so what a turn sends and what a record of the
    /// turn says it was offered cannot disagree.
    #[must_use]
    pub fn schemas_offered(
        &self,
        names: &[String],
        all_tools_mode: &str,
        active: &[String],
    ) -> Vec<ToolSchema> {
        self.offer(&ToolOffer {
            names,
            all_tools_mode,
            active,
        })
        .schemas
    }

    /// A handle for browsing this registry's tools that does not keep it
    /// alive; see [`ToolCatalog`].
    #[must_use]
    pub fn catalog(&self) -> ToolCatalog {
        ToolCatalog {
            tools: Arc::downgrade(&self.tools),
            preloaded: Arc::clone(&self.preloaded),
            loaded: Arc::clone(&self.loaded),
        }
    }

    /// Notes the tools the session has loaded as its next request is
    /// planned (`active`), so browsing can tell them from those still to
    /// load. Derived state for wording only: it never decides what a request
    /// carries or what a load activates; the kernel's record does.
    pub fn note_loaded(&self, active: &[String]) {
        if let Ok(mut loaded) = self.loaded.write() {
            if loaded.as_slice() != active {
                *loaded = active.to_vec();
            }
        }
    }

    /// The tools a successful `call` asks to have offered from now on, in the
    /// order it asked ([`Tool::activated_tools`] of the tool it names).
    #[must_use]
    pub fn activations(&self, call: &ToolCall) -> Vec<String> {
        self.get(&call.name)
            .map(|tool| tool.activated_tools(&call.args))
            .unwrap_or_default()
    }

    /// Records that in one reply the model made `calls` without having loaded
    /// their tools.
    pub fn hold_back(&self, calls: &[ToolCallId]) {
        let Ok(mut held) = self.held_back.lock() else {
            return;
        };
        held.defined.clear();
        for call in calls {
            if held.calls.insert(*call) {
                held.order.push_back(*call);
            }
        }
        while held.order.len() > HELD_BACK_CAPACITY {
            if let Some(oldest) = held.order.pop_front() {
                held.calls.remove(&oldest);
            }
        }
    }

    /// Whether `call` was held back, forgetting it: the answer is `true` once.
    pub fn take_held_back(&self, call: ToolCallId) -> bool {
        let Ok(mut held) = self.held_back.lock() else {
            return false;
        };
        let was_held = held.calls.remove(&call);
        if was_held {
            held.order.retain(|id| *id != call);
        }
        was_held
    }

    /// Whether the definition of `tool` was not yet given in answer to a held
    /// back call of the same reply, noting that it is now: the answer is
    /// `true` once a reply.
    pub fn first_definition(&self, tool: &str) -> bool {
        self.held_back
            .lock()
            .map_or(true, |mut held| held.defined.insert(tool.to_string()))
    }
}

/// The bytes one tool's definition adds to a request: its name, its
/// description and its parameter schema, as [`schema_of`] sends them.
fn definition_bytes(tool: &dyn Tool) -> usize {
    let schema = schema_of(tool, tool.is_mcp());
    schema.name.len() + schema.description.len() + schema.parameters.to_string().len()
}

/// The names of `tools` (one app's, in name order) to load for a mention:
/// all of them, in name order, while their definitions fit
/// [`MENTION_BUDGET_BYTES`]; otherwise the ones that answer `request` best
/// first, then the rest by name, each while it still fits.
fn within_budget(tools: &[&Arc<dyn Tool>], request: &str) -> Vec<String> {
    let sizes: Vec<usize> = tools.iter().map(|t| definition_bytes(t.as_ref())).collect();
    if sizes.iter().sum::<usize>() <= MENTION_BUDGET_BYTES {
        return tools.iter().map(|t| t.name().to_string()).collect();
    }
    let descriptors: Vec<ToolDescriptor> = tools
        .iter()
        .map(|t| ToolDescriptor::of(t.as_ref()))
        .collect();
    let ranked = crate::Bm25Ranker.rank_now(request, &descriptors);
    let mut order: Vec<usize> = ranked
        .iter()
        .filter_map(|r| descriptors.iter().position(|d| d.name == r.name))
        .collect();
    for i in 0..tools.len() {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    let mut spent = 0;
    let mut chosen = Vec::new();
    for i in order {
        if spent + sizes[i] <= MENTION_BUDGET_BYTES {
            spent += sizes[i];
            chosen.push(tools[i].name().to_string());
        }
    }
    chosen
}

fn tools_in_mode(tools: &ToolTable, mode: AgentMode) -> Vec<Arc<dyn Tool>> {
    tools.read().map_or_else(
        |_| Vec::new(),
        |tools| {
            tools
                .values()
                .filter(|t| t.modes().contains(&mode))
                .cloned()
                .collect()
        },
    )
}

/// A read-only view of a registry's tools, for a tool that lives inside the
/// registry and so cannot own it.
///
/// Holds the registry's tool table weakly: the discovery tool is itself in
/// that table, and a strong handle would keep the table, and so the tool
/// holding the handle, alive forever. Once the registry is gone every query
/// answers as if no tool were registered.
#[derive(Clone)]
pub struct ToolCatalog {
    tools: Weak<ToolTable>,
    preloaded: Arc<RwLock<Vec<String>>>,
    loaded: Arc<RwLock<Vec<String>>>,
}

impl ToolCatalog {
    fn table(&self) -> Option<Arc<ToolTable>> {
        self.tools.upgrade()
    }

    /// The descriptors of the tools `mode` has that a request does not carry
    /// unless they are loaded: every non-core, non-preloaded tool, sorted by
    /// name.
    #[must_use]
    pub fn deferred_descriptors(&self, mode: AgentMode) -> Vec<ToolDescriptor> {
        let Some(table) = self.table() else {
            return Vec::new();
        };
        let preloaded = self.preloaded.read().map(|p| p.clone()).unwrap_or_default();
        let mut descriptors: Vec<_> = tools_in_mode(&table, mode)
            .iter()
            .filter(|t| !is_core(t.as_ref()) && !preloaded.iter().any(|n| n == t.name()))
            .map(|t| ToolDescriptor::of(t.as_ref()))
            .collect();
        descriptors.sort_by(|a, b| a.name.cmp(&b.name));
        descriptors
    }

    /// The registered tool `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.table()?.read().ok()?.get(name).cloned()
    }

    /// The descriptor of the registered tool `name`.
    #[must_use]
    pub fn describe(&self, name: &str) -> Option<ToolDescriptor> {
        self.get(name).map(|t| ToolDescriptor::of(t.as_ref()))
    }

    /// `true` when `name` is registered and deferred (not core).
    #[must_use]
    pub fn is_deferred(&self, name: &str) -> bool {
        self.get(name).is_some_and(|t| !is_core(t.as_ref()))
    }

    /// Whether `name` is in the session's tool list already: core,
    /// preloaded, or loaded as of the last planned request
    /// ([`ToolRegistry::note_loaded`]).
    #[must_use]
    pub fn is_offered(&self, name: &str) -> bool {
        let Some(tool) = self.get(name) else {
            return false;
        };
        let listed = |held: &RwLock<Vec<String>>| {
            held.read()
                .is_ok_and(|names| names.iter().any(|n| n == name))
        };
        is_core(tool.as_ref()) || listed(&self.preloaded) || listed(&self.loaded)
    }

    /// The names of the connected servers' tools that `mode` has and the
    /// session offers already, in the order they are offered in.
    #[must_use]
    pub fn offered_server_tools(&self, mode: AgentMode) -> Vec<String> {
        let held =
            |names: &RwLock<Vec<String>>| names.read().map(|n| n.clone()).unwrap_or_default();
        let mut offered = held(&self.preloaded);
        offered.extend(held(&self.loaded));
        let mut seen = HashSet::new();
        offered.retain(|name| {
            seen.insert(name.clone())
                && self
                    .get(name)
                    .is_some_and(|tool| tool.is_mcp() && tool.modes().contains(&mode))
        });
        offered
    }

    /// [`Self::deferred_descriptors`] without the tools the session has
    /// loaded: what is really still to load.
    #[must_use]
    pub fn unloaded_descriptors(&self, mode: AgentMode) -> Vec<ToolDescriptor> {
        let mut descriptors = self.deferred_descriptors(mode);
        descriptors.retain(|d| !self.is_offered(&d.name));
        descriptors
    }

    /// The full definition of the registered tool `name`.
    #[must_use]
    pub fn definition(&self, name: &str) -> Option<ToolSchema> {
        self.get(name).map(|t| schema_of(t.as_ref(), t.is_mcp()))
    }
}
