// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small for its clients. If your team needs expertise in deferred tool
// disclosure for agents then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec: a registry that discloses tools on demand offers the model a
//! small core set plus the tools it has loaded, in an order that only ever
//! grows, and keeps the legacy full listing available unchanged.

use async_trait::async_trait;
use serde_json::{json, Value};

use sven_hsm::ToolCapability;
use sven_tool_registry::{
    ApprovalPolicy, Disclosure, Tool, ToolCall, ToolOffer, ToolOutput, ToolRegistry, ToolSchema,
    DISCOVERY_TOOL,
};
use sven_vocab::AgentMode;

/// A tool with a deliberately bulky schema, so the cost of offering it shows.
struct Stub {
    name: &'static str,
    capability: ToolCapability,
    mcp: bool,
    modes: &'static [AgentMode],
}

fn stub(name: &'static str) -> Stub {
    Stub {
        name,
        capability: ToolCapability::ReadFile,
        mcp: false,
        modes: &[AgentMode::Research, AgentMode::Plan, AgentMode::Agent],
    }
}

#[async_trait]
impl Tool for Stub {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "A long description that a model would otherwise read on every request. Details follow."
    }
    fn summary(&self) -> &str {
        "A stub tool for the disclosure spec."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"x": {"type": "string", "description": "x ".repeat(60)}}})
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn modes(&self) -> &[AgentMode] {
        self.modes
    }
    fn is_mcp(&self) -> bool {
        self.mcp
    }
    fn kernel_capability(&self) -> ToolCapability {
        self.capability
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        ToolOutput::ok(&call.id, "ran")
    }
}

fn registry(disclosure: Disclosure) -> ToolRegistry {
    let mut reg = ToolRegistry::new();
    for name in [
        DISCOVERY_TOOL,
        "shell",
        "read_file",
        "write_file",
        "web_fetch",
        "task",
        "search_docs",
    ] {
        reg.register(stub(name));
    }
    reg.register(Stub {
        mcp: true,
        capability: ToolCapability::NetworkAccess,
        ..stub("files-search")
    });
    reg.set_disclosure(disclosure);
    reg
}

fn offer<'a>(active: &'a [String]) -> ToolOffer<'a> {
    ToolOffer {
        names: &[],
        all_tools_mode: "agent",
        active,
    }
}

fn names(schemas: &[ToolSchema]) -> Vec<&str> {
    schemas.iter().map(|s| s.name.as_str()).collect()
}

fn tokens(schemas: &[ToolSchema]) -> usize {
    schemas
        .iter()
        .map(|s| (s.name.len() + s.description.len() + s.parameters.to_string().len()).div_ceil(4))
        .sum()
}

#[test]
fn a_core_only_request_carries_fewer_schema_tokens_than_the_full_one() {
    let full = registry(Disclosure::Full).offer(&offer(&[])).schemas;
    let deferred = registry(Disclosure::Deferred).offer(&offer(&[])).schemas;

    assert_eq!(
        names(&deferred),
        ["read_file", "shell", "tools", "write_file"],
        "core tools, sorted by name; nothing deferred, MCP included"
    );
    // What deferral saves is exactly the deferred tools' definitions: the
    // core-only request carries the core tools as the full one does, and
    // nothing else (a fixed share like a ratio would hinge on how small the
    // stubs' schemas are, and on what every definition carries).
    let core_in_full: Vec<ToolSchema> = full
        .iter()
        .filter(|s| names(&deferred).contains(&s.name.as_str()))
        .cloned()
        .collect();
    assert_eq!(tokens(&deferred), tokens(&core_in_full));
    assert!(
        tokens(&deferred) < tokens(&full),
        "core-only {} vs full {}",
        tokens(&deferred),
        tokens(&full)
    );
}

#[test]
fn full_disclosure_is_the_legacy_listing_exactly() {
    let reg = registry(Disclosure::Full);
    let legacy = reg.schemas_for_mode(AgentMode::Agent);
    let offered = reg.offer(&offer(&["web_fetch".to_string()])).schemas;
    assert_eq!(offered, legacy);
    assert!(reg.offer(&offer(&[])).withheld.is_empty());
}

#[test]
fn loading_adds_the_schema_after_the_core_tools_in_load_order() {
    let reg = registry(Disclosure::Deferred);
    let active: Vec<String> = ["web_fetch", "files-search", "search_docs"]
        .map(String::from)
        .into();

    let offered = reg.offer(&offer(&active));
    assert_eq!(
        names(&offered.schemas),
        [
            "read_file",
            "shell",
            "tools",
            "write_file",
            "web_fetch",
            "files-search",
            "search_docs"
        ],
        "core first and stable, then loaded tools exactly as they were loaded"
    );

    // Loading one more tool only appends: the list before it is a prefix of
    // the list after it, which is what lets a provider keep its cached prefix.
    let more: Vec<String> = active.iter().cloned().chain(["task".into()]).collect();
    let later = reg.offer(&offer(&more)).schemas;
    assert_eq!(&later[..offered.schemas.len()], &offered.schemas[..]);
    assert_eq!(later.last().map(|s| s.name.as_str()), Some("task"));
}

#[test]
fn what_is_not_loaded_is_withheld_and_what_is_loaded_is_not() {
    let reg = registry(Disclosure::Deferred);
    let offered = reg.offer(&offer(&["task".to_string()]));
    assert_eq!(
        offered.withheld,
        ["files-search", "search_docs", "web_fetch"]
    );
}

#[test]
fn a_tool_outside_the_mode_is_never_offered_even_when_loaded() {
    let mut reg = registry(Disclosure::Deferred);
    reg.register(Stub {
        modes: &[AgentMode::Agent],
        ..stub("agent_only")
    });
    let active = ["agent_only".to_string()];
    let research = reg
        .offer(&ToolOffer {
            names: &[],
            all_tools_mode: "research",
            active: &active,
        })
        .schemas;
    assert!(!names(&research).contains(&"agent_only"));
}

#[test]
fn tools_a_state_names_explicitly_are_offered_in_full_whatever_their_class() {
    let reg = registry(Disclosure::Deferred);
    let wanted = ["task".to_string(), "read_file".to_string()];
    let offered = reg.offer(&ToolOffer {
        names: &wanted,
        all_tools_mode: "",
        active: &[],
    });
    assert_eq!(names(&offered.schemas), ["read_file", "task"]);
    assert!(offered.withheld.is_empty());
}

#[test]
fn without_a_discovery_tool_nothing_is_withheld() {
    // Deferring tools nobody can load would strand them.
    let mut reg = registry(Disclosure::Deferred);
    assert!(reg.remove(DISCOVERY_TOOL));
    let offered = reg.offer(&offer(&[]));
    assert_eq!(offered.schemas.len(), 7);
    assert!(offered.withheld.is_empty());
}

#[test]
fn a_call_held_back_is_reported_once() {
    let reg = registry(Disclosure::Deferred);
    let call = sven_hsm::ToolCallId::new();
    reg.hold_back(&[call]);
    assert!(reg.take_held_back(call));
    assert!(!reg.take_held_back(call));
}

/// A connector added while a session runs changes nothing a model request
/// carries until the model loads one of its tools: the definitions are
/// byte-identical, so the provider's cached prefix holds.
#[test]
fn a_connector_added_mid_session_leaves_the_requests_definitions_byte_identical() {
    let reg = registry(Disclosure::Deferred);
    let mcp = |name: &'static str| -> std::sync::Arc<dyn Tool> {
        std::sync::Arc::new(Stub {
            mcp: true,
            capability: ToolCapability::NetworkAccess,
            ..stub(name)
        })
    };
    reg.replace_mcp_tools(vec![mcp("connectors-github__list_issues")]);
    let loaded = vec!["connectors-github__list_issues".to_string()];
    // What a provider is sent of each definition, in order.
    let bytes = |active: &[String]| {
        let sent: Vec<Value> = reg
            .offer(&offer(active))
            .schemas
            .iter()
            .map(|s| json!([s.name, s.description, s.parameters, s.is_mcp]))
            .collect();
        serde_json::to_vec(&sent).unwrap()
    };
    let (before_none, before_loaded) = (bytes(&[]), bytes(&loaded));

    reg.replace_mcp_tools(vec![
        mcp("connectors-github__list_issues"),
        mcp("connectors-cloudflare__list_buckets"),
        mcp("connectors-cloudflare__create_bucket"),
    ]);
    assert_eq!(
        bytes(&[]),
        before_none,
        "nothing loaded: the core tools alone, as before"
    );
    assert_eq!(
        bytes(&loaded),
        before_loaded,
        "a loaded tool's definition is sent as before"
    );
    // The new tools are found by searching, not sent.
    let withheld = reg.offer(&offer(&loaded)).withheld;
    assert!(withheld
        .iter()
        .any(|n| n == "connectors-cloudflare__list_buckets"));
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

#[test]
fn preloaded_tools_follow_the_core_tools_in_the_order_named_and_stay_put() {
    let reg = registry(Disclosure::Deferred);
    let unknown = reg.set_preload(&strings(&["web_fetch", "task", "shell", "task"]));
    assert!(unknown.is_empty(), "{unknown:?}");

    let first = reg.offer(&offer(&[])).schemas;
    assert_eq!(
        names(&first),
        [
            "read_file",
            "shell",
            "tools",
            "write_file",
            "web_fetch",
            "task"
        ],
        "core in name order, then the preloaded in config order; a core name is a no-op"
    );

    let later = strings(&["search_docs", "web_fetch"]);
    let after = reg.offer(&offer(&later)).schemas;
    assert_eq!(
        &names(&after)[..names(&first).len()],
        names(&first),
        "the list the provider cached stays a prefix"
    );
    assert_eq!(names(&after)[first.len()..], ["search_docs"]);
}

/// A tool that joins after the first request, as a late server's tool does
/// when it is preloaded once the server answers, goes after every tool the
/// model was already offered, loaded or preloaded.
#[test]
fn a_tool_preloaded_late_is_offered_after_the_tools_already_offered() {
    let reg = registry(Disclosure::Deferred);
    reg.set_preload(&strings(&["task"]));
    let first = reg.offer(&offer(&[])).schemas;

    let loaded = strings(&["web_fetch"]);
    let second = reg.offer(&offer(&loaded)).schemas;
    reg.add_preload(&strings(&["files-search"]));
    let third = reg.offer(&offer(&loaded)).schemas;

    assert_eq!(&names(&second)[..first.len()], names(&first));
    assert_eq!(&names(&third)[..second.len()], names(&second));
    assert_eq!(
        names(&third).last(),
        Some(&"files-search"),
        "the late preload is the last, not before the tool the model loaded"
    );
}

#[test]
fn a_preloaded_tool_is_not_withheld_nor_listed_as_deferred() {
    let reg = registry(Disclosure::Deferred);
    reg.set_preload(&strings(&["task"]));
    let offered = reg.offer(&offer(&[]));
    assert!(!offered.withheld.contains(&"task".to_string()));
    let listed: Vec<_> = reg
        .catalog()
        .deferred_descriptors(AgentMode::Agent)
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert!(!listed.contains(&"task".to_string()), "{listed:?}");
    assert!(listed.contains(&"search_docs".to_string()), "{listed:?}");
}

#[test]
fn preloading_reports_the_names_the_registry_does_not_have() {
    let reg = registry(Disclosure::Deferred);
    let unknown = reg.set_preload(&strings(&["nope", "task", "nope"]));
    assert_eq!(unknown, ["nope"], "reported once, the rest still preloaded");
    assert_eq!(
        names(&reg.offer(&offer(&[])).schemas).last().copied(),
        Some("task")
    );
}

fn mcp_stub(name: &'static str) -> Stub {
    Stub {
        mcp: true,
        capability: ToolCapability::NetworkAccess,
        ..stub(name)
    }
}

/// A registry with the accounts' tools of a connectors server (`<server>-<account>__<tool>`).
fn registry_with_accounts() -> ToolRegistry {
    let mut reg = registry(Disclosure::Deferred);
    for name in [
        "connectors-notes_main__get_note",
        "connectors-notes_main__list_notes",
        "connectors-github_work__create_issue",
        "connectors-github_home__create_issue",
    ] {
        reg.register(mcp_stub(name));
    }
    reg
}

fn said(prefixes: &[&str]) -> Vec<String> {
    prefixes.iter().map(|p| (*p).to_string()).collect()
}

#[test]
fn the_skill_tool_is_offered_from_the_first_request_without_a_load() {
    // The skill list in the prompt and the note on a named app both say to
    // load a skill: the tool that does it is in the list before anything is
    // loaded.
    let mut reg = registry(Disclosure::Deferred);
    reg.register(stub("skill"));
    let offered = reg.offer(&offer(&[]));
    assert!(
        names(&offered.schemas).contains(&"skill"),
        "{:?}",
        names(&offered.schemas)
    );
    assert!(!offered.withheld.iter().any(|n| n == "skill"));
}

#[test]
fn a_mention_names_the_tools_to_load_and_offers_nothing_itself() {
    let reg = registry_with_accounts();
    assert!(reg.mention_activations(&[], "agent", "").is_empty());
    let before = names(&reg.offer(&offer(&[])).schemas)
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();

    assert_eq!(
        reg.mention_activations(
            &said(&["connectors-notes_main__", "connectors-github_work__"]),
            "agent",
            "",
        ),
        [
            "connectors-notes_main__get_note",
            "connectors-notes_main__list_notes",
            "connectors-github_work__create_issue"
        ],
        "in the order mentioned, by name within each; the account nobody named is not there"
    );
    assert_eq!(
        names(&reg.offer(&offer(&[])).schemas),
        before,
        "a request carries them only once they are loaded into the session"
    );
}

#[test]
fn a_mention_loads_nothing_where_every_tool_is_offered_or_the_prefix_names_nothing() {
    let mut full = registry(Disclosure::Full);
    full.register(mcp_stub("connectors-notes_main__get_note"));
    assert!(full
        .mention_activations(&said(&["connectors-notes_main__"]), "agent", "")
        .is_empty());

    let reg = registry_with_accounts();
    assert!(reg
        .mention_activations(&said(&["connectors-notes_main__"]), "", "")
        .is_empty());
    assert_eq!(
        reg.mention_activations(&said(&["connectors-nobody_main__", "web"]), "agent", ""),
        ["web_fetch"],
        "a prefix names the tools it starts, core tools never"
    );
}

/// Registers `count` tools of the `big_main` account, named `tool<n>`.
fn register_many(reg: &mut ToolRegistry, count: usize) {
    for n in 0..count {
        let name: &'static str =
            Box::leak(format!("connectors-big_main__tool{n:03}").into_boxed_str());
        reg.register(mcp_stub(name));
    }
}

/// The bytes of the definitions `names` would add to a request.
fn definition_bytes(reg: &ToolRegistry, names: &[String]) -> usize {
    reg.schemas_for_names(names)
        .iter()
        .map(|s| s.name.len() + s.description.len() + s.parameters.to_string().len())
        .sum()
}

#[test]
fn a_mentioned_app_whose_definitions_fit_the_budget_is_loaded_whole() {
    // An app with more tools than any count cap would take (a large
    // knowledge server serves about seventy): every one is loaded, so the tools its
    // workflows start with are never the ones left out.
    let mut reg = registry_with_accounts();
    register_many(&mut reg, 80);
    reg.register(mcp_stub("connectors-big_main__search_opportunities"));
    let loaded = reg.mention_activations(
        &said(&["connectors-big_main__"]),
        "agent",
        "@big list open jobs in stockholm",
    );
    assert_eq!(loaded.len(), 81, "{loaded:?}");
    assert!(definition_bytes(&reg, &loaded) <= sven_tool_registry::MENTION_BUDGET_BYTES);
    let mut sorted = loaded.clone();
    sorted.sort();
    assert_eq!(loaded, sorted, "within the budget the order is by name");
}

#[test]
fn an_app_over_the_budget_loads_what_the_request_asks_for_first_and_the_rest_stay_searchable() {
    let mut reg = registry_with_accounts();
    register_many(&mut reg, 900);
    reg.register(mcp_stub("connectors-big_main__search_opportunities"));
    reg.register(mcp_stub("connectors-big_main__search_places"));
    let request = "@big list open opportunities in a places search";
    let loaded = reg.mention_activations(&said(&["connectors-big_main__"]), "agent", request);

    assert!(loaded.len() < 902, "the budget bounds a very large app");
    assert!(definition_bytes(&reg, &loaded) <= sven_tool_registry::MENTION_BUDGET_BYTES);
    for wanted in [
        "connectors-big_main__search_opportunities",
        "connectors-big_main__search_places",
    ] {
        assert!(
            loaded.iter().any(|n| n == wanted),
            "{wanted} not in {loaded:?}"
        );
    }
    assert_eq!(
        loaded,
        reg.mention_activations(&said(&["connectors-big_main__"]), "agent", request),
        "the same mention of the same tools loads the same list in the same order"
    );
    let listed: Vec<_> = reg
        .catalog()
        .deferred_descriptors(AgentMode::Agent)
        .into_iter()
        .map(|d| d.name)
        .collect();
    let left = listed
        .iter()
        .find(|n| n.starts_with("connectors-big_main__") && !loaded.contains(n))
        .expect("something is left out");
    assert!(listed.contains(left), "what is left out stays searchable");
}
