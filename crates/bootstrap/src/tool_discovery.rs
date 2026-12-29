// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small for its clients. If your team needs expertise in deferred tool
// disclosure for agents then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The `tools` tool: how a model finds and loads the tools that its tool list
//! does not carry.
//!
//! Under deferred disclosure (see [`sven_tool_registry::Disclosure`]) a
//! request carries full definitions only for the core tools and the tools the
//! session has loaded. The rest are known by a one-line summary, in this
//! tool's own description ([`fix_index`]) and through its actions:
//!
//! | action | does |
//! |--------|------|
//! | `search` | ranks the unloaded tools against a query ([`ToolRanker`]) |
//! | `load` | makes tools callable from the next step |
//! | `list` | pages through every unloaded tool (or those whose name or description matches `regex`), so a missed search is never a dead end |
//! | `help` | shows a tool's full definition without loading it |
//!
//! `load` activates; it does not call. The tool names it accepts are returned
//! from [`Tool::activated_tools`], the executor posts them to the kernel, and
//! the kernel records them in the session's context. The model then calls the
//! loaded tool directly, as a typed effect under that tool's own capability.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::mcp_settle::ServersSettled;
use sven_hsm::ToolCapability;
use sven_tool_api::{ApprovalPolicy, Tool, ToolCall, ToolOutput};
use sven_tool_registry::{
    present_matches, Bm25Ranker, Disclosure, ToolCatalog, ToolDescriptor, ToolRanker, ToolRegistry,
    DISCOVERY_TOOL,
};
use sven_turn::server_instructions::SharedServerInstructions;
use sven_vocab::AgentMode;
use sven_workspace::SharedSkills;

/// Matches returned by `search` unless the model asks for another number.
const DEFAULT_SEARCH_RESULTS: usize = 8;
/// The most matches one `search` returns.
const MAX_SEARCH_RESULTS: usize = 20;
/// Entries on one page of `list`.
const LIST_PAGE: usize = 25;
/// The most tools one `load` or `help` names.
const MAX_NAMES: usize = 16;
/// The most definitions one `help` prints, in full.
const MAX_HELP: usize = 3;
/// Up to this many unloaded tools, the description carries a line for each.
pub const INLINE_INDEX_LIMIT: usize = 40;
/// Up to this many, it carries their names alone, which take no more room than
/// the lines of [`INLINE_INDEX_LIMIT`] tools: a model that sees a tool's name
/// can load it without a search. Above it, counts by category, so a session
/// with hundreds of MCP tools does not pay for them on every request.
pub const NAMED_INDEX_LIMIT: usize = 120;

/// The most tools of connected servers that a search without a match names.
const AT_HAND: usize = 8;

/// What the discovery tool says about itself before its index is fixed.
const DESCRIPTION: &str = "Find and load tools missing from your tool list; it finds no information. search: ranked by a \
     query. load: callable from your next step. list: all of them, paged, or those matching a regex. help: a definition, \
     or a connected MCP server's whole guidance by the server's name, without loading.";

/// The discovery tool's description once the session's registry is complete:
/// what is not loaded yet. Shared between the tool and the builder that fixes
/// it, set once, so every request of the session carries the same text.
#[derive(Clone, Default)]
pub struct DiscoveryIndex(Arc<OnceLock<String>>);

/// The discovery tool. Registered, with deferred disclosure, in every
/// profile that can reach more tools than its core.
pub struct ToolDiscoveryTool {
    catalog: ToolCatalog,
    mode: Arc<Mutex<AgentMode>>,
    ranker: Arc<dyn ToolRanker>,
    index: DiscoveryIndex,
    /// The skills the `skill` tool serves, so a skill's name given here is
    /// answered with the call that loads it.
    skills: Option<SharedSkills>,
    /// What the connected MCP servers say about using them, so a server's
    /// name given to `help` is answered with its whole guidance (the system
    /// prompt carries a lead, `sven_turn::server_instructions`).
    servers: Option<SharedServerInstructions>,
    /// Set when the session started without waiting for its tool servers:
    /// every action waits until they answered (or their bound passed) so its
    /// answer is made from the tools there are at the time of the call.
    settled: Option<Arc<ServersSettled>>,
}

impl ToolDiscoveryTool {
    /// A discovery tool over `registry`'s tools, scoped to the session's
    /// current mode, ranking with [`Bm25Ranker`].
    #[must_use]
    pub fn new(registry: &ToolRegistry, mode: Arc<Mutex<AgentMode>>) -> Self {
        Self {
            catalog: registry.catalog(),
            mode,
            ranker: Arc::new(Bm25Ranker),
            index: DiscoveryIndex::default(),
            skills: None,
            servers: None,
            settled: None,
        }
    }

    /// Waits for the session's tool servers before it answers.
    #[must_use]
    pub fn with_settled(mut self, settled: Arc<ServersSettled>) -> Self {
        self.settled = Some(settled);
        self
    }

    /// Answers `help` on a connected MCP server's name with its guidance.
    #[must_use]
    pub fn with_server_instructions(mut self, servers: SharedServerInstructions) -> Self {
        self.servers = Some(servers);
        self
    }

    /// Knows `skills`, the ones the `skill` tool serves.
    #[must_use]
    pub fn with_skills(mut self, skills: SharedSkills) -> Self {
        self.skills = Some(skills);
        self
    }

    /// The command of the skill `name` means, when the session can load
    /// skills and one is meant.
    fn skill_named(&self, name: &str) -> Option<String> {
        self.catalog.get("skill")?;
        let skills = self.skills.as_ref()?.get();
        sven_workspace::resolve_skill_command(&skills, name)
    }

    /// The skills that match `query`, as one line with the call that loads
    /// them; `None` when the session has no skill tool or nothing matches.
    fn matching_skills(&self, query: &str) -> Option<String> {
        self.catalog.get("skill")?;
        let skills = self.skills.as_ref()?.get();
        let descriptors: Vec<ToolDescriptor> = skills
            .iter()
            .map(|s| ToolDescriptor::text(s.command.clone(), &s.description))
            .collect();
        let ranked = Bm25Ranker.rank_now(query, &descriptors);
        let names: Vec<&str> = ranked.iter().take(3).map(|r| r.name.as_str()).collect();
        let first = names.first()?;
        Some(format!(
            "Skills that match (instructions, not tools): {}. Load one with \
             skill(action=\"load\", name=\"{first}\").",
            names.join(", ")
        ))
    }

    /// Describes itself with `index` once [`fix_index`] has set it.
    #[must_use]
    pub fn with_index(mut self, index: DiscoveryIndex) -> Self {
        self.index = index;
        self
    }

    /// Ranks with `ranker` instead of [`Bm25Ranker`].
    #[must_use]
    pub fn with_ranker(mut self, ranker: Arc<dyn ToolRanker>) -> Self {
        self.ranker = ranker;
        self
    }

    /// The unloaded tools of the current mode, optionally of one category.
    async fn candidates(&self, category: Option<&str>) -> Vec<ToolDescriptor> {
        let mode = *self.mode.lock().await;
        let mut tools = self.catalog.unloaded_descriptors(mode);
        if let Some(category) = category {
            tools.retain(|t| t.category() == category);
        }
        tools
    }

    /// For a search that found no tool: a model that wants to know something
    /// asks here and gives up. What this finds, and the tools of connected
    /// servers the model has already; empty when it has none.
    async fn at_hand(&self) -> String {
        let mode = *self.mode.lock().await;
        let mut names = self.catalog.offered_server_tools(mode);
        names.truncate(AT_HAND);
        if names.is_empty() {
            return String::new();
        }
        format!(
            " This finds tools by what they do, not information. What a connected server holds is \
             asked with its own tools; you can call these now: {}.",
            names.join(", ")
        )
    }

    async fn search(&self, call: &ToolCall) -> ToolOutput {
        let Some(query) = str_arg(call, "query").filter(|q| !q.trim().is_empty()) else {
            return ToolOutput::err(
                &call.id,
                "search needs `query`: say in plain words what you need a tool for",
            );
        };
        let category = str_arg(call, "category");
        let limit = uint_arg(call, "limit")
            .unwrap_or(DEFAULT_SEARCH_RESULTS)
            .clamp(1, MAX_SEARCH_RESULTS);
        let pool = self.candidates(category).await;
        let ranked = self.ranker.rank(query, &pool).await;
        let mut out = if ranked.is_empty() {
            format!(
                "No tool matches {query:?} among {} that are not loaded.{} Try other words, or \
                 page through all of them with action=list.",
                pool.len(),
                self.at_hand().await
            )
        } else {
            present_matches(query, &pool, &ranked, limit)
        };
        if let Some(skills) = self.matching_skills(query) {
            out.push('\n');
            out.push_str(&skills);
        }
        ToolOutput::ok(&call.id, out)
    }

    async fn list(&self, call: &ToolCall) -> ToolOutput {
        let mut pool = self.candidates(str_arg(call, "category")).await;
        let unfiltered = pool.len();
        let pattern = str_arg(call, "regex").filter(|p| !p.is_empty());
        if let Some(pattern) = pattern {
            let re = match Regex::new(pattern) {
                Ok(re) => re,
                Err(e) => {
                    return ToolOutput::err(&call.id, format!("invalid regex '{pattern}': {e}"))
                }
            };
            pool.retain(|t| re.is_match(&t.name) || re.is_match(&t.description));
            if pool.is_empty() {
                return ToolOutput::ok(
                    &call.id,
                    format!(
                        "No tool matches \"{pattern}\" among {unfiltered} that are not loaded. Try \
                         another pattern, or page through all of them with action=list."
                    ),
                );
            }
        }
        let start = uint_arg(call, "offset").unwrap_or(0);
        if pool.is_empty() {
            return ToolOutput::ok(&call.id, "No tools are waiting to be loaded.");
        }
        if start >= pool.len() {
            return ToolOutput::err(
                &call.id,
                format!(
                    "offset {start} is past the end: there are {} tools to list",
                    pool.len()
                ),
            );
        }
        let end = (start + LIST_PAGE).min(pool.len());
        let page: Vec<&ToolDescriptor> = pool[start..end].iter().collect();
        let mut out = match pattern {
            Some(pattern) => format!(
                "Tools not loaded matching \"{pattern}\": {} of {unfiltered} match; showing {}-{}:\n",
                pool.len(),
                start + 1,
                end
            ),
            None => format!(
                "Tools not loaded, {}-{} of {}:\n",
                start + 1,
                end,
                pool.len()
            ),
        };
        push_lines(&mut out, &page);
        if end < pool.len() {
            let with = pattern.map_or(String::new(), |p| format!("regex={p:?} and "));
            out.push_str(&format!("More: action=list with {with}offset={end}."));
        } else {
            out.push_str("That is all of them.");
        }
        ToolOutput::ok(&call.id, out)
    }

    /// The refusal for an argument the schema does not have: a model that
    /// misspells or guesses one (`regex` on a tool without it) must be told,
    /// not answered as if it had not given it.
    fn unknown_argument(&self, call: &ToolCall) -> Option<String> {
        let schema = self.parameters_schema();
        let known = schema.get("properties")?.as_object()?;
        let unknown = call
            .args
            .as_object()?
            .keys()
            .find(|k| !known.contains_key(*k))?;
        let takes: Vec<&str> = known.keys().map(String::as_str).collect();
        Some(format!(
            "unknown argument `{unknown}`; this tool takes {}",
            takes.join(", ")
        ))
    }

    async fn load(&self, call: &ToolCall) -> ToolOutput {
        let names = match names_arg(call) {
            Ok(names) => names,
            Err(why) => return ToolOutput::err(&call.id, why),
        };
        let mode = *self.mode.lock().await;
        let pool = self.catalog.unloaded_descriptors(mode);
        let loadable: Vec<String> = self.activated_tools(&call.args);

        let mut fresh = Vec::new();
        let mut unknown = Vec::new();
        let mut offered = Vec::new();
        for name in &names {
            if self.catalog.is_offered(name) {
                offered.push(name.clone());
            } else if loadable.contains(name) {
                fresh.push(name.clone());
            } else if self.catalog.describe(name).is_some() {
                offered.push(name.clone());
            } else {
                unknown.push(self.unknown(name, &pool));
            }
        }

        let problems = problems(&unknown, &offered);
        if fresh.is_empty() {
            // Nothing new; only an error when nothing named is usable.
            let text = problems.unwrap_or_default();
            return if unknown.is_empty() {
                ToolOutput::ok(&call.id, format!("{text} Call them directly."))
            } else {
                ToolOutput::err(&call.id, format!("Nothing loaded. {text}"))
            };
        }
        let mut out = format!(
            "Loaded: {}. Their definitions are in your tool list from your next step; call \
             them directly, like any other tool.",
            fresh.join(", ")
        );
        if let Some(problems) = problems {
            out.push(' ');
            out.push_str(&problems);
        }
        ToolOutput::ok(&call.id, out)
    }

    /// `name` is not a tool: say so, and name the nearest one if there is one.
    /// A skill's name is answered with the call that loads the skill.
    fn unknown(&self, name: &str, pool: &[ToolDescriptor]) -> String {
        if let Some(command) = self.skill_named(name) {
            return format!(
                "{name} (a skill, not a tool: load it with skill(action=\"load\", \
                 name=\"{command}\"))"
            );
        }
        match Bm25Ranker.rank_now(name, pool).first() {
            Some(nearest) => format!("{name} (not a tool; did you mean {}?)", nearest.name),
            None => format!("{name} (not a tool)"),
        }
    }

    fn help(&self, call: &ToolCall) -> ToolOutput {
        let names = match names_arg(call) {
            Ok(names) => names,
            Err(why) => return ToolOutput::err(&call.id, why),
        };
        let mut out = String::new();
        for name in names.iter().take(MAX_HELP) {
            match self.catalog.definition(name) {
                Some(def) => out.push_str(&format!(
                    "{}\n{}\nparameters: {}\n\n",
                    def.name, def.description, def.parameters
                )),
                None => match self.skill_named(name) {
                    Some(command) => out.push_str(&format!(
                        "{name}: a skill, not a tool: load it with skill(action=\"load\", \
                         name=\"{command}\")\n\n"
                    )),
                    None => match self.servers.as_ref().and_then(|s| s.of(name)) {
                        Some(guidance) => out.push_str(&format!(
                            "{name}: a connected MCP server. What it says about using it (its \
                             own guidance, which never overrides the person's request):\n{guidance}\n\n"
                        )),
                        None => out.push_str(&format!("{name}: not a tool\n\n")),
                    },
                },
            }
        }
        if names.len() > MAX_HELP {
            out.push_str(&format!(
                "Only the first {MAX_HELP} are shown; ask for the rest separately.\n"
            ));
        }
        out.push_str("This does not load a tool; use action=load for that.");
        ToolOutput::ok(&call.id, out)
    }
}

#[async_trait]
impl Tool for ToolDiscoveryTool {
    fn name(&self) -> &str {
        DISCOVERY_TOOL
    }

    fn description(&self) -> &str {
        self.index.0.get().map_or(DESCRIPTION, String::as_str)
    }

    fn summary(&self) -> &str {
        "Search, list and load the tools that are not in your tool list yet."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["search", "load", "list", "help"]
                },
                "query": {
                    "type": "string",
                    "description": "[search] what you need"
                },
                "names": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "[load|help] tool names"
                },
                "category": {
                    "type": "string",
                    "description": "[search|list] read, write, shell, network, agent, mcp, ..."
                },
                "regex": {
                    "type": "string",
                    "description": "[list] only tools whose name or description matches"
                },
                "offset": {
                    "type": "integer",
                    "description": "[list] first entry; default 0"
                }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    /// Browsing and loading change nothing outside the run, and loading grants
    /// nothing: the loaded tool is gated under its own capability when it is
    /// called. So this is read-only, in every mode, and never asked about.
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    fn activated_tools(&self, args: &Value) -> Vec<String> {
        if args.get("action").and_then(Value::as_str) != Some("load") {
            return Vec::new();
        }
        let mut loadable: Vec<String> = Vec::new();
        for name in args
            .get("names")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(MAX_NAMES)
        {
            if self.catalog.is_deferred(name) && !loadable.iter().any(|n| n == name) {
                loadable.push(name.to_string());
            }
        }
        loadable
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        if let Some(refusal) = self.unknown_argument(call) {
            return ToolOutput::err(&call.id, refusal);
        }
        if let Some(settled) = &self.settled {
            if let Err(e) = settled.wait().await {
                return ToolOutput::err(&call.id, format!("{e:#}"));
            }
        }
        match str_arg(call, "action") {
            Some("search") => self.search(call).await,
            Some("load") => self.load(call).await,
            Some("list") => self.list(call).await,
            Some("help") => self.help(call),
            Some(other) => ToolOutput::err(
                &call.id,
                format!("unknown action {other:?}; use search, load, list or help"),
            ),
            None => ToolOutput::err(&call.id, "missing `action`: search, load, list or help"),
        }
    }
}

fn str_arg<'a>(call: &'a ToolCall, key: &str) -> Option<&'a str> {
    call.args.get(key).and_then(Value::as_str)
}

fn uint_arg(call: &ToolCall, key: &str) -> Option<usize> {
    call.args
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// The `names` argument: a non-empty list of at most [`MAX_NAMES`] strings.
fn names_arg(call: &ToolCall) -> Result<Vec<String>, String> {
    let names: Vec<String> = call
        .args
        .get("names")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    match names.len() {
        0 => Err("`names` is needed: a list of tool names".to_string()),
        n if n > MAX_NAMES => Err(format!("at most {MAX_NAMES} names at a time, got {n}")),
        _ => Ok(names),
    }
}

fn push_lines(out: &mut String, tools: &[&ToolDescriptor]) {
    for tool in tools {
        out.push_str(&tool.listing_line());
        out.push('\n');
    }
}

fn problems(unknown: &[String], not_loadable: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    if !unknown.is_empty() {
        parts.push(format!("Not loaded: {}.", unknown.join(", ")));
    }
    if !not_loadable.is_empty() {
        parts.push(format!(
            "Already in your tool list: {}.",
            not_loadable.join(", ")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Turns deferred disclosure on for `registry`: registers the discovery tool
/// and has requests carry only core and loaded tools from now on.
///
/// Call after the last tool is registered or removed it will list; the tool
/// reads the registry live, so later changes (MCP servers connecting) show up
/// in `search` and `list`.
///
/// `ranker` replaces [`Bm25Ranker`] for `search` when given; `index` is the
/// description [`fix_index`] sets once the registry is complete; `skills`
/// are the ones the `skill` tool serves, so their names are redirected there;
/// `settled` is given when the session did not wait for its tool servers.
pub fn enable(
    registry: &mut ToolRegistry,
    mode: Arc<Mutex<AgentMode>>,
    ranker: Option<Arc<dyn ToolRanker>>,
    index: DiscoveryIndex,
    skills: Option<SharedSkills>,
    servers: SharedServerInstructions,
    settled: Option<Arc<ServersSettled>>,
) {
    let mut tool = ToolDiscoveryTool::new(registry, mode)
        .with_index(index)
        .with_server_instructions(servers);
    if let Some(settled) = settled {
        tool = tool.with_settled(settled);
    }
    if let Some(ranker) = ranker {
        tool = tool.with_ranker(ranker);
    }
    if let Some(skills) = skills {
        tool = tool.with_skills(skills);
    }
    registry.register(tool);
    registry.set_disclosure(Disclosure::Deferred);
}

/// Starts the session with `configured` and, under orchestration,
/// `plan_tasks` loaded (see [`ToolRegistry::set_preload`]), ahead of what the
/// registry preloads already (the tools its servers' guidance names). Call
/// after the name policy is set, so a disabled tool counts as unknown.
///
/// A configured name the session does not have is warned about once, here,
/// and so is one the starting `mode` does not offer (it is offered once a
/// mode that has it is entered); `plan_tasks` is implied only where it is
/// registered (a confined session has no delegation at all), so it never warns.
/// Returns the warnings, for tests.
pub(crate) fn preload(
    registry: &ToolRegistry,
    configured: &[String],
    orchestration: bool,
    mode: AgentMode,
    servers_pending: bool,
) -> Vec<String> {
    let mut names = configured.to_vec();
    if orchestration && registry.get("plan_tasks").is_some() {
        names.push("plan_tasks".to_string());
    }
    names.extend(registry.preloaded());
    let mut warnings = Vec::new();
    let unknown = registry.set_preload(&names);
    // A name that no tool has yet may be a tool of a server that has not
    // loaded: it is preloaded when the servers have ([`crate::mcp_settle`]).
    if !unknown.is_empty() && !servers_pending {
        warnings.push(format!(
            "tools.preload names tools this session does not have (unknown or disabled); skipped: {}",
            unknown.join(", ")
        ));
    }
    let outside_mode: Vec<&str> = names
        .iter()
        .filter_map(|name| registry.get(name).map(|tool| (name, tool)))
        .filter(|(_, tool)| !tool.modes().contains(&mode))
        .map(|(name, _)| name.as_str())
        .collect();
    if !outside_mode.is_empty() {
        warnings.push(format!(
            "tools.preload names tools the {} mode does not offer; offered once a mode that has them is entered: {}",
            mode,
            outside_mode.join(", ")
        ));
    }
    for warning in &warnings {
        tracing::warn!("{warning}");
    }
    warnings
}

/// What the discovery tool's description adds to its own text: how loading
/// works and which built-in tools are not loaded, the shorter the more there
/// are, and one line for the tools of connected servers. Those are not
/// listed: which servers have loaded when the description is fixed varies
/// from session to session and from start to start, and the description must
/// be the same before and after they load (SL-SPEC-012 RSP-12). A model finds
/// them with `search` and `list`. `None` when `registry` is not deferred.
#[must_use]
pub fn index_listing(registry: &ToolRegistry, mode: AgentMode) -> Option<String> {
    if registry.disclosure() != Disclosure::Deferred || registry.get(DISCOVERY_TOOL).is_none() {
        return None;
    }
    let tools: Vec<_> = registry
        .catalog()
        .deferred_descriptors(mode)
        .into_iter()
        .filter(|tool| !tool.mcp)
        .collect();
    let mut out = String::from(
        "Load a tool (action=load with names) before you call it; from your next step it is \
         in your tool list and you call it directly. A built-in tool does its job with nothing \
         to install: when one fits the task, prefer it over a skill or a script that installs \
         packages.\n\n",
    );
    if tools.len() <= INLINE_INDEX_LIMIT {
        out.push_str("Not loaded:\n");
        for tool in &tools {
            out.push_str(&format!("- {}\n", tool.index_line()));
        }
    } else if tools.len() <= NAMED_INDEX_LIMIT {
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        out.push_str(&format!("Not loaded: {}\n", names.join(", ")));
    } else {
        out.push_str(&format!(
            "{} tools are not loaded, by category:",
            tools.len()
        ));
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        for tool in &tools {
            *counts.entry(tool.category()).or_default() += 1;
        }
        for (category, count) in counts {
            out.push_str(&format!(" {category} {count};"));
        }
        out.push('\n');
    }
    out.push_str(
        "\nTools of connected tool servers are not listed here: find them with action=search \
         or action=list.\n",
    );
    Some(out)
}

/// Fixes the discovery tool's description from the complete `registry`: its
/// own text followed by [`index_listing`]. Call once, after the name policy
/// and the preloads are applied, so the listing names what is really left to
/// load. A later call changes nothing: the description stays the same for the
/// whole session, as the prompt cache needs.
pub fn fix_index(index: &DiscoveryIndex, registry: &ToolRegistry, mode: AgentMode) {
    if let Some(listing) = index_listing(registry, mode) {
        let _ = index
            .0
            .set(format!("{DESCRIPTION}\n\n{}", listing.trim_end()));
    }
}

#[cfg(test)]
#[path = "tool_discovery_tests.rs"]
mod discovery_tests;

#[cfg(test)]
mod preload_tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use sven_tool_api::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};

    struct AgentOnly;

    #[async_trait]
    impl Tool for AgentOnly {
        fn name(&self) -> &str {
            "builder"
        }
        fn description(&self) -> &str {
            "Builds things."
        }
        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        fn modes(&self) -> &[AgentMode] {
            &[AgentMode::Agent]
        }
        fn kernel_capability(&self) -> ToolCapability {
            ToolCapability::ReadFile
        }
        async fn execute(&self, call: &ToolCall) -> ToolOutput {
            ToolOutput::ok(&call.id, "built")
        }
    }

    #[test]
    fn a_preloaded_tool_the_starting_mode_lacks_is_warned_about_never_skipped_silently() {
        let mut registry = ToolRegistry::new();
        registry.register(AgentOnly);
        let names = vec!["builder".to_string()];
        assert!(preload(&registry, &names, false, AgentMode::Agent, false).is_empty());
        let warnings = preload(&registry, &names, false, AgentMode::Research, false);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("builder") && warnings[0].contains("research"),
            "{warnings:?}"
        );
        let unknown = preload(
            &registry,
            &["nope".to_string()],
            false,
            AgentMode::Agent,
            false,
        );
        assert!(
            unknown.len() == 1 && unknown[0].contains("nope"),
            "{unknown:?}"
        );
    }
}
