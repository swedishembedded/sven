// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for getting AI agents to the
// right tool in one step for its clients. If your team needs expertise in
// agent tool discovery then you can procure our services by sending an email
// to info@swedishembedded.com.
//! Spec: the discovery tool never sends a model in a circle. A skill's name
//! given to it is answered with the call that loads the skill, a tool already
//! in the list is said to be there, and browsing shows only what is still to
//! load.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use sven_hsm::ToolCapability;
use sven_tool_api::{ApprovalPolicy, Tool, ToolCall, ToolOutput};
use sven_tool_registry::{ToolRegistry, DISCOVERY_TOOL};
use sven_vocab::AgentMode;
use sven_workspace::{SharedSkills, SkillInfo};

use super::{enable, index_listing, DiscoveryIndex, INLINE_INDEX_LIMIT, NAMED_INDEX_LIMIT};
use sven_turn::server_instructions::{ServerInstructions, SharedServerInstructions};

struct Named(&'static str, bool);

#[async_trait]
impl Tool for Named {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "Searches notes by topic."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn is_mcp(&self) -> bool {
        self.1
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        ToolOutput::ok(&call.id, "ran")
    }
}

fn skill(command: &str, description: &str) -> SkillInfo {
    SkillInfo {
        command: command.to_string(),
        name: command.to_string(),
        description: description.to_string(),
        version: None,
        skill_md_path: std::path::PathBuf::new(),
        skill_dir: std::path::PathBuf::new(),
        content: String::new(),
        sven_meta: None,
        origin: sven_workspace::SkillOrigin::Project,
        held: None,
    }
}

/// A session with an app's tools and skills, and the skill tool.
fn session() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Named("skill", false));
    registry.register(Named("connectors-notes_main__search_notes", true));
    registry.register(Named("connectors-notes_main__get_note", true));
    let skills = SharedSkills::new(vec![skill(
        "notes_main__find-notes",
        "Find notes about a topic and summarise them.",
    )]);
    let servers = SharedServerInstructions::default();
    servers.set(vec![ServerInstructions {
        server: "notes".into(),
        text: "The person's notes: keep what they ask you to remember here, and read them for what they know.".into(),
    }]);
    enable(
        &mut registry,
        Arc::new(Mutex::new(AgentMode::Agent)),
        None,
        DiscoveryIndex::default(),
        Some(skills),
        servers,
        None,
    );
    registry
}

/// The system prompt carries a lead of each server's guidance; `help` on the
/// server's name answers the whole of it, and the tool's description says so.
#[tokio::test]
async fn help_on_a_connected_servers_name_answers_its_whole_guidance() {
    let registry = session();
    let out = discover(&registry, json!({"action": "help", "names": ["notes"]})).await;
    assert!(
        out.content.contains("notes: a connected MCP server"),
        "{}",
        out.content
    );
    assert!(
        out.content
            .contains("keep what they ask you to remember here"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("never overrides the person's request"),
        "{}",
        out.content
    );
    let unknown = discover(&registry, json!({"action": "help", "names": ["nowhere"]})).await;
    assert!(
        unknown.content.contains("nowhere: not a tool"),
        "{}",
        unknown.content
    );
    let tool = registry.get(DISCOVERY_TOOL).unwrap();
    assert!(tool
        .description()
        .contains("a connected MCP server's whole guidance"));
}

async fn discover(registry: &ToolRegistry, args: Value) -> ToolOutput {
    registry
        .get(DISCOVERY_TOOL)
        .expect("the discovery tool")
        .execute(&ToolCall {
            id: "t".into(),
            name: DISCOVERY_TOOL.into(),
            args,
        })
        .await
}

#[tokio::test]
async fn loading_a_skill_by_any_of_its_names_answers_the_call_that_loads_it() {
    let registry = session();
    for written in [
        "notes_main__find-notes",
        "connectors-notes_main__find-notes",
        "find-notes",
    ] {
        let out = discover(&registry, json!({"action": "load", "names": [written]})).await;
        assert!(
            out.content
                .contains(r#"skill(action="load", name="notes_main__find-notes")"#),
            "{written}: {}",
            out.content
        );
        assert!(!out.content.contains("did you mean"), "{}", out.content);
        assert!(registry
            .activations(&ToolCall {
                id: "t".into(),
                name: DISCOVERY_TOOL.into(),
                args: json!({"action": "load", "names": [written]}),
            })
            .is_empty());
    }
}

#[tokio::test]
async fn a_tool_already_in_the_list_is_said_to_be_there_and_is_not_offered_again() {
    let registry = session();
    let loaded = "connectors-notes_main__search_notes";
    registry.note_loaded(&[loaded.to_string()]);

    let out = discover(&registry, json!({"action": "load", "names": [loaded]})).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("Already in your tool list"),
        "{}",
        out.content
    );
    assert!(!out.content.starts_with("Loaded"), "{}", out.content);

    let core = discover(&registry, json!({"action": "load", "names": ["skill"]})).await;
    assert!(
        core.content.contains("Already in your tool list"),
        "{}",
        core.content
    );

    let found = discover(
        &registry,
        json!({"action": "search", "query": "search notes"}),
    )
    .await;
    assert!(
        !found.content.contains(&format!("- {loaded}")),
        "{}",
        found.content
    );
    let listed = discover(&registry, json!({"action": "list"})).await;
    assert!(!listed.content.contains(loaded), "{}", listed.content);
    assert!(
        listed.content.contains("connectors-notes_main__get_note"),
        "{}",
        listed.content
    );
}

#[tokio::test]
async fn a_search_names_the_skills_that_match_with_the_call_that_loads_them() {
    let registry = session();
    let out = discover(
        &registry,
        json!({"action": "search", "query": "find notes topic"}),
    )
    .await;
    assert!(
        out.content.contains("notes_main__find-notes"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains(r#"skill(action="load""#),
        "{}",
        out.content
    );
}

/// The index of a session with `count` built-in tools to load, named
/// `server__tool_<n>`, and `servers` tools of connected servers.
fn index_with(count: usize, servers: usize) -> String {
    let mut registry = ToolRegistry::new();
    for n in 0..count {
        let name: &'static str = Box::leak(format!("server__tool_{n}").into_boxed_str());
        registry.register(Named(name, false));
    }
    for n in 0..servers {
        let name: &'static str = Box::leak(format!("notes__tool_{n}").into_boxed_str());
        registry.register(Named(name, true));
    }
    enable(
        &mut registry,
        Arc::new(Mutex::new(AgentMode::Agent)),
        None,
        DiscoveryIndex::default(),
        None,
        SharedServerInstructions::default(),
        None,
    );
    index_listing(&registry, AgentMode::Agent).expect("an index")
}

fn index_of(count: usize) -> String {
    index_with(count, 0)
}

/// Spec (SL-SPEC-012 RSP-12): the description does not depend on which tool
/// servers have loaded, so it is the same before and after they do.
#[test]
fn the_index_is_the_same_before_and_after_the_tool_servers_load() {
    let before = index_with(3, 0);
    let after = index_with(3, 50);
    assert_eq!(before, after);
    assert!(!after.contains("notes__tool_0"), "{after}");
    assert!(after.contains("tool servers"), "{after}");
}

#[test]
fn one_tool_more_shortens_the_index_and_never_hides_the_names() {
    let described = index_of(INLINE_INDEX_LIMIT);
    assert!(
        described.contains("- server__tool_0: Searches notes by topic."),
        "{described}"
    );

    for count in [INLINE_INDEX_LIMIT + 1, NAMED_INDEX_LIMIT] {
        let named = index_of(count);
        assert!(!named.contains("Searches notes"), "{named}");
        let names = named
            .rsplit("Not loaded: ")
            .next()
            .and_then(|rest| rest.lines().next())
            .expect("the names");
        assert_eq!(names.trim_end().split(", ").count(), count, "{named}");
        assert!(names.contains(&format!("server__tool_{}", count - 1)));
    }

    let counted = index_of(NAMED_INDEX_LIMIT + 1);
    assert!(!counted.contains("server__tool_0"), "{counted}");
    assert!(
        counted.contains(&format!("{} tools are not loaded", NAMED_INDEX_LIMIT + 1)),
        "{counted}"
    );
}

#[tokio::test]
async fn a_list_filtered_by_regex_shows_only_the_matches_and_says_it_is_filtered() {
    let registry = session();
    let out = discover(&registry, json!({"action": "list", "regex": "get_note"})).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("connectors-notes_main__get_note"),
        "{}",
        out.content
    );
    assert!(
        !out.content.contains("search_notes"),
        "only the match is listed: {}",
        out.content
    );
    assert!(
        out.content.contains("matching \"get_note\"") && out.content.contains("1 of 2"),
        "the page says it is filtered and how many of the tools match: {}",
        out.content
    );

    let by_description = discover(
        &registry,
        json!({"action": "list", "regex": "^Searches notes"}),
    )
    .await;
    assert!(
        by_description.content.contains("search_notes")
            && by_description.content.contains("get_note"),
        "the pattern is also held to the description: {}",
        by_description.content
    );

    let none = discover(&registry, json!({"action": "list", "regex": "zzz"})).await;
    assert!(!none.is_error, "{}", none.content);
    assert!(
        none.content.contains("No tool matches") && none.content.contains("zzz"),
        "{}",
        none.content
    );
}

#[tokio::test]
async fn an_invalid_regex_is_refused_with_its_reason() {
    let registry = session();
    let out = discover(&registry, json!({"action": "list", "regex": "(notes"})).await;
    assert!(out.is_error, "{}", out.content);
    assert!(out.content.contains("invalid regex"), "{}", out.content);
    assert!(out.content.contains("(notes"), "{}", out.content);
}

#[tokio::test]
async fn an_argument_the_tool_does_not_have_is_refused_by_name() {
    let registry = session();
    for args in [
        json!({"action": "list", "pattern": "notes"}),
        json!({"action": "search", "query": "notes", "filter": "x"}),
    ] {
        let out = discover(&registry, args).await;
        assert!(out.is_error, "{}", out.content);
        let named = if out.content.contains("`pattern`") {
            "pattern"
        } else {
            "filter"
        };
        assert!(
            out.content.contains(&format!("`{named}`")) && out.content.contains("regex"),
            "the refusal names the argument and lists the ones the tool takes: {}",
            out.content
        );
    }
}

/// A model that wants to know something asks the tool that finds tools, reads
/// "no tool matches" and gives up. The answer says what this tool is not for
/// and which tools of the connected servers it already has.
#[tokio::test]
async fn a_question_put_to_the_finder_of_tools_is_sent_to_the_tools_at_hand() {
    let registry = session();
    registry.set_preload(&["connectors-notes_main__search_notes".to_string()]);
    for call in [
        json!({"action": "search", "query": "drum speed of the winch MW-238 in rpm"}),
        json!({"action": "search", "category": "none", "query": "drum speed"}),
    ] {
        let out = discover(&registry, call).await;
        assert!(!out.is_error && out.content.contains("No tool matches"));
        assert!(
            out.content.contains("not information")
                && out.content.contains("connectors-notes_main__search_notes"),
            "{}",
            out.content
        );
        assert!(!out.content.contains("get_note"), "{}", out.content);
    }
    let without = session();
    let out = discover(&without, json!({"action": "search", "query": "drum speed"})).await;
    assert!(!out.content.contains("not information"), "{}", out.content);
}
