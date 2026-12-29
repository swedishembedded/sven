// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

//! Spec tests of the `loop` tool (SL-SPEC-014 11.3, 11.4, CAP-1, TOL-1,
//! TOL-2, FLD-10): against an in-memory host, with the engine's own rules.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_harness_spec::edit::revision_digest;
use sven_harness_spec::HarnessBundle;
use sven_hsm::ToolCapability;
use sven_interaction::pane::{FieldState, LoopState, PaneField, PaneHeader};
use sven_interaction::{Action, LoopPane};
use sven_tool_api::tool::{Tool, ToolCall};
use sven_vocab::loop_plan::ValueSource;

use super::*;

const PLAN: &str = "name: refactor\nvariables:\n  files: { type: json, description: \"Paths to refactor, as a JSON array\" }\nworkflow:\n  - name: list\n    task: \"List the files. Set `files`.\"\n    vars: { files: required }\n  - name: each\n    for_each: { source: { variable: files } }\n    do:\n      - { name: refactor, task: \"Refactor {{ item }}\" }\n      - { name: test, command: \"cargo test\", repair: { attempts: 3 } }\n  - name: wrap\n    task: Summarise.\n";

#[derive(Debug, Default)]
struct State {
    held: Option<Held>,
    pane: Option<LoopPane>,
    accepted: Vec<Change>,
    fills: Vec<PreFill>,
    controls: Vec<Control>,
    saved: Vec<String>,
    values: std::collections::BTreeMap<String, Value>,
}

/// A host that holds one plan and keeps what it is told.
#[derive(Debug, Default)]
struct Memory {
    state: Mutex<State>,
    driven: std::sync::atomic::AtomicBool,
    desk: Arc<sven_harness_runtime::LoopDesk>,
}

impl Memory {
    fn with_plan(protected: &[&str]) -> Arc<Self> {
        let bundle = sven_harness_spec::plan_author::compose(PLAN).unwrap();
        let memory = Self::default();
        memory.state.lock().unwrap().held = Some(Held {
            digest: revision_digest(&bundle),
            bundle,
            protected: protected.iter().map(|s| (*s).to_string()).collect(),
            started: BTreeSet::new(),
            run_active: false,
            source: None,
        });
        Arc::new(memory)
    }

    fn held(&self) -> Held {
        self.state.lock().unwrap().held.clone().unwrap()
    }
}

#[async_trait]
impl ConversationLoop for Memory {
    fn peek(&self) -> Option<Held> {
        self.state.lock().unwrap().held.clone()
    }

    async fn pane(&self) -> Option<LoopPane> {
        self.state.lock().unwrap().pane.clone()
    }

    async fn accept(&self, change: Change) -> Result<String, String> {
        let mut state = self.state.lock().unwrap();
        let protected = state
            .held
            .as_ref()
            .map(|h| h.protected.clone())
            .unwrap_or_default();
        state.held = Some(Held {
            digest: revision_digest(&change.bundle),
            bundle: change.bundle.clone(),
            protected,
            started: BTreeSet::new(),
            run_active: false,
            source: change.source.clone(),
        });
        state.accepted.push(change);
        Ok("accepted".into())
    }

    async fn fills(&self) -> Result<std::collections::BTreeMap<String, Value>, String> {
        Ok(self.state.lock().unwrap().values.clone())
    }

    async fn yaml(&self) -> Result<String, String> {
        let state = self.state.lock().unwrap();
        let held = state.held.as_ref().ok_or("no plan")?;
        sven_harness_spec::plan_template::loop_yaml(&held.bundle, &state.values)
            .map_err(|p| sven_harness_spec::plan_author::describe(&p))
    }

    async fn fill(&self, fill: PreFill) -> Result<(), String> {
        self.state.lock().unwrap().fills.push(fill);
        Ok(())
    }

    async fn control(&self, control: Control) -> Result<String, String> {
        self.state.lock().unwrap().controls.push(control);
        Ok("done".into())
    }

    async fn saved(&self, name: &str) -> Result<(), String> {
        self.state.lock().unwrap().saved.push(name.to_string());
        Ok(())
    }

    fn drives(&self) -> bool {
        self.driven.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn desk(&self) -> Option<Arc<sven_harness_runtime::LoopDesk>> {
        Some(Arc::clone(&self.desk))
    }
}

fn tool(memory: &Arc<Memory>) -> LoopTool {
    LoopTool::new(Some(memory.clone() as Arc<dyn ConversationLoop>), None)
}

/// A call as the machine stamps it: made in the person's own turn.
async fn run(tool: &LoopTool, args: Value) -> (bool, String) {
    run_stamped(tool, args, "person").await
}

/// A call made in a turn that a loop prompt started.
async fn run_in_loop(tool: &LoopTool, args: Value) -> (bool, String) {
    run_stamped(tool, args, "loop").await
}

async fn run_stamped(tool: &LoopTool, mut args: Value, origin: &str) -> (bool, String) {
    args[sven_vocab::loop_calls::TURN_ORIGIN_ARG] = json!(origin);
    let out = tool
        .execute(&ToolCall {
            id: "c".into(),
            name: "loop".into(),
            args,
        })
        .await;
    (out.is_error, out.content)
}

fn edit(ops: Value) -> Value {
    json!({"action": "edit", "ops": ops})
}

fn open_loop_turn(memory: &Memory) {
    memory
        .desk
        .open(&memory.held().bundle.compile().unwrap().plan);
    memory.desk.begin_turn();
}

#[tokio::test]
async fn each_refusal_names_the_argument_and_what_to_do() {
    let memory = Memory::with_plan(&[]);
    let tool = tool(&memory);
    for (args, argument, fix) in [
        (
            json!({"action": "write"}),
            "`from`/`document`",
            "exactly one",
        ),
        (
            json!({"action": "write", "document": "name: x\nworkflow:\n  - { name: a, task: t }\nvariables:\n  f: { type: string }\n", "replace": true}),
            "variables.f",
            "description",
        ),
        (
            edit(json!([{"op": "remove", "step": "nope"}])),
            "ops[0].step",
            "the steps are",
        ),
        (
            edit(json!([{"op": "add", "step": "x", "with": null}])),
            "ops[0].with",
            "YAML",
        ),
        (
            json!({"action": "edit", "ops": []}),
            "`ops`",
            "at least one",
        ),
        (
            json!({"action": "fill", "name": "nope", "value": 1}),
            "",
            "fields",
        ),
        (
            json!({"action": "control", "do": "explode"}),
            "`do`",
            "start, pause",
        ),
        (json!({"action": "search"}), "retired", "`find`"),
        (json!({"action": "run"}), "retired", "`control`"),
    ] {
        let (is_error, text) = run(&tool, args.clone()).await;
        assert!(is_error, "{args}: {text}");
        assert!(
            text.contains(argument) && text.contains(fix),
            "{args}: {text}"
        );
    }
}

#[tokio::test]
async fn a_write_replaces_a_plan_only_when_told_to_and_a_bad_document_changes_nothing() {
    let memory = Memory::with_plan(&[]);
    let tool = tool(&memory);
    let document = "name: small\nworkflow:\n  - { name: a, task: Do it }\n";
    let (error, text) = run(&tool, json!({"action": "write", "document": document})).await;
    assert!(error && text.contains("replace"), "{text}");
    let (error, text) = run(&tool, json!({"action": "write", "document": "name: x\nworkflow:\n  - { name: a }\n", "replace": true})).await;
    assert!(error, "{text}");
    assert!(memory.state.lock().unwrap().accepted.is_empty());
    let (error, text) = run(
        &tool,
        json!({"action": "write", "document": document, "replace": true}),
    )
    .await;
    assert!(!error, "{text}");
    let state = memory.state.lock().unwrap();
    assert_eq!(state.accepted.len(), 1);
    assert_eq!(
        state.accepted[0].by,
        sven_vocab::loop_plan::ChangedBy::ModelInPersonTurn
    );
}

#[tokio::test]
async fn a_write_with_a_run_that_has_not_ended_is_refused() {
    let memory = Memory::with_plan(&[]);
    memory
        .state
        .lock()
        .unwrap()
        .held
        .as_mut()
        .unwrap()
        .run_active = true;
    let (error, text) = run(
        &tool(&memory),
        json!({"action": "write", "document": "name: a\nworkflow:\n  - { name: a, task: t }\n", "replace": true}),
    )
    .await;
    assert!(error && text.contains("has not ended"), "{text}");
}

#[tokio::test]
async fn an_edit_that_does_not_compile_changes_nothing() {
    let memory = Memory::with_plan(&[]);
    let before = memory.held().digest;
    let (error, text) = run(
        &tool(&memory),
        edit(json!([{"op": "change", "step": "wrap", "with": "vars: { nothing: required }"}])),
    )
    .await;
    assert!(error, "{text}");
    assert!(memory.state.lock().unwrap().accepted.is_empty());
    assert_eq!(memory.held().digest, before);
}

#[tokio::test]
async fn an_edit_by_step_name_is_accepted_with_who_made_it_and_what_it_did() {
    let memory = Memory::with_plan(&[]);
    let (error, text) = run(
        &tool(&memory),
        edit(json!([{"op": "add", "step": "lint", "with": "task: Lint it", "after": "list"}])),
    )
    .await;
    assert!(!error, "{text}");
    assert!(text.contains("lint"), "{text}");
    let state = memory.state.lock().unwrap();
    assert_eq!(state.accepted[0].operations, ["add step lint"]);
    assert_eq!(state.accepted[0].kind, ChangeKind::Edit);
}

#[tokio::test]
async fn in_a_turn_a_loop_prompt_started_a_protected_step_cannot_be_removed_or_changed() {
    let memory = Memory::with_plan(&["wrap"]);
    let tool = tool(&memory);
    for ops in [
        json!([{"op": "remove", "step": "wrap"}]),
        json!([{"op": "change", "step": "wrap", "with": "task: other"}]),
        // a command step is protected whoever wrote it
        json!([{"op": "remove", "step": "test"}]),
    ] {
        let (error, text) = run_in_loop(&tool, edit(ops.clone())).await;
        assert!(error && text.contains("protected"), "{ops}: {text}");
    }
    assert!(memory.state.lock().unwrap().accepted.is_empty());
    let (error, text) = run_in_loop(
        &tool,
        edit(json!([{"op": "add", "step": "more", "with": "task: more", "after": "wrap"}])),
    )
    .await;
    assert!(!error, "the model may add steps in a loop's turn: {text}");
    let (error, _) = run_in_loop(&tool, json!({"action": "control", "do": "start"})).await;
    assert!(error, "only pause is the model's own in a loop's turn");
}

#[tokio::test]
async fn in_a_persons_turn_a_removal_of_a_protected_step_is_gated_as_an_approval() {
    let memory = Memory::with_plan(&["wrap"]);
    let tool = tool(&memory);
    let gated = |args: Value| tool.call_capability(&args);
    assert_eq!(
        gated(edit(json!([{"op": "remove", "step": "wrap"}]))),
        ToolCapability::ExecuteShell
    );
    assert_eq!(
        gated(edit(
            json!([{"op": "change", "step": "wrap", "with": "task: reworded"}])
        )),
        ToolCapability::ReadFile,
        "the prompt of a protected message step can always change in a person's turn"
    );
    assert_eq!(
        gated(edit(json!([{"op": "add", "step": "x", "with": "task: t"}]))),
        ToolCapability::ReadFile
    );
    assert_eq!(
        gated(json!({"action": "control", "do": "rerun", "step": "list"})),
        ToolCapability::ExecuteShell,
        "run again is put to the person (RER-7)"
    );
    assert_eq!(gated(json!({"action": "save"})), ToolCapability::WriteFile);
    assert_eq!(gated(json!({"action": "report"})), ToolCapability::ReadFile);
    // The call that was approved goes through.
    let (error, text) = run(&tool, edit(json!([{"op": "remove", "step": "wrap"}]))).await;
    assert!(!error, "{text}");
}

#[tokio::test]
async fn a_started_step_cannot_be_changed_by_anyone() {
    let memory = Memory::with_plan(&[]);
    memory
        .state
        .lock()
        .unwrap()
        .held
        .as_mut()
        .unwrap()
        .started
        .insert("list".into());
    let (error, text) = run(
        &tool(&memory),
        edit(json!([{"op": "change", "step": "list", "with": "task: other"}])),
    )
    .await;
    assert!(
        error && text.contains("started") && text.contains("run again"),
        "{text}"
    );
}

fn frozen_pane() -> LoopPane {
    LoopPane {
        header: PaneHeader {
            name: "refactor".into(),
            state: LoopState::Running,
            steps: 3,
            current: Some(2),
            caption: String::new(),
            main: sven_interaction::pane::Control {
                action: Action::Pause,
                label: "Pause".into(),
                available: true,
                reason: None,
            },
            building: false,
            loading: false,
            elapsed_ms: None,
        },
        revision: 1,
        by: None,
        source: None,
        differs_from_source: false,
        rows: Vec::new(),
        fields: vec![PaneField {
            name: "files".into(),
            description: "Paths".into(),
            required: false,
            state: FieldState::Filled {
                value: "[\"a.rs\"]".into(),
                source: ValueSource::Model,
                found_at: None,
            },
            can_change: false,
            frozen_by: Some("each".into()),
        }],
        menu: Vec::new(),
    }
}

#[tokio::test]
async fn a_fill_into_a_frozen_list_is_refused_in_the_call() {
    let memory = Memory::with_plan(&[]);
    memory.state.lock().unwrap().pane = Some(frozen_pane());
    open_loop_turn(&memory);
    let (error, text) = run(
        &tool(&memory),
        json!({"action": "fill", "name": "files", "value": ["b.rs"]}),
    )
    .await;
    assert!(
        error && text.contains("frozen") && text.contains("add a step after"),
        "{text}"
    );
    assert!(
        memory.desk.end_turn().is_empty(),
        "nothing was kept for the turn's end"
    );
}

#[tokio::test]
async fn a_fill_during_a_run_goes_to_the_desk_and_before_the_start_to_the_plan() {
    let memory = Memory::with_plan(&[]);
    let tool = tool(&memory);
    let (error, text) = run(
        &tool,
        json!({"action": "fill", "name": "files", "value": ["a.rs"], "where": "grep"}),
    )
    .await;
    assert!(!error, "{text}");
    assert_eq!(memory.state.lock().unwrap().fills[0].name, "files");
    // A json field also takes its value as JSON text.
    let (error, text) = run(
        &tool,
        json!({"action": "fill", "name": "files", "value": "[\"b.rs\"]"}),
    )
    .await;
    assert!(!error, "{text}");
    assert_eq!(memory.state.lock().unwrap().fills[1].value, json!(["b.rs"]));
    open_loop_turn(&memory);
    let (error, text) = run(
        &tool,
        json!({"action": "fill", "name": "files", "value": ["c.rs"]}),
    )
    .await;
    assert!(!error, "{text}");
    assert_eq!(memory.desk.end_turn().len(), 1);
}

#[tokio::test]
async fn report_answers_at_the_desk_and_only_in_a_loop_prompts_turn() {
    let memory = Memory::with_plan(&[]);
    let tool = tool(&memory);
    let report = json!({"action": "report", "status": "done", "evidence": "tests pass", "obstacle": null, "needs": null});
    let (error, _) = run(&tool, report.clone()).await;
    assert!(error);
    open_loop_turn(&memory);
    let (error, text) = run(&tool, report).await;
    assert!(!error, "{text}");
    assert_eq!(
        tool.call_capability(&json!({"action": "report"})),
        ToolCapability::ReadFile,
        "a state that may not start children can still report"
    );
}

#[tokio::test]
async fn control_reaches_the_host_and_a_session_with_no_host_says_why() {
    let memory = Memory::with_plan(&[]);
    let tool = tool(&memory);
    assert!(
        !run(&tool, json!({"action": "control", "do": "start"}))
            .await
            .0
    );
    assert!(
        !run(
            &tool,
            json!({"action": "control", "do": "rerun", "step": "list"})
        )
        .await
        .0
    );
    assert_eq!(
        memory.state.lock().unwrap().controls,
        [
            Control::Start,
            Control::Rerun {
                step: "list".into(),
                item: None,
                with_stale: false
            }
        ]
    );
    let alone = LoopTool::new(None, None);
    let (error, text) = run(&alone, json!({"action": "write", "document": "x"})).await;
    assert!(error && text.contains("no loop of its own"), "{text}");
    // Present everywhere, and finds loops with no host (TOL-1).
    assert!(!run(&alone, json!({"action": "find", "query": "x"})).await.0);
}

#[tokio::test]
async fn save_keeps_the_plan_in_the_library_under_its_source_or_a_new_name() {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join(".agents")).unwrap();
    let memory = Memory::with_plan(&[]);
    memory.state.lock().unwrap().held.as_mut().unwrap().source = Some("each-item".into());
    let tool = LoopTool::new(
        Some(memory.clone() as Arc<dyn ConversationLoop>),
        Some(project.path().into()),
    )
    .with_library(Arc::new(DirectoryLibrary::new(
        Some(project.path().into()),
        None,
    )));
    let (error, text) = run(&tool, json!({"action": "save"})).await;
    assert!(!error && text.contains("each-item"), "{text}");
    let (error, text) = run(&tool, json!({"action": "save", "as_new": true})).await;
    assert!(!error && text.contains("refactor"), "{text}");
    assert!(project
        .path()
        .join(".agents/loops/refactor/harness.yaml")
        .is_file());
    // Each save made the plan that loop (SAV-1: "Update <name>" follows).
    assert_eq!(
        memory.state.lock().unwrap().saved,
        ["each-item", "refactor"]
    );
    assert!(run_in_loop(&tool, json!({"action": "save"})).await.0);
}

#[tokio::test]
async fn read_gives_the_pane_a_saved_loop_or_one_step_in_full() {
    let memory = Memory::with_plan(&[]);
    memory.state.lock().unwrap().pane = Some(frozen_pane());
    let tool = tool(&memory);
    let (_, text) = run(&tool, json!({"action": "read"})).await;
    assert!(
        text.contains("Loop \"refactor\"") && text.contains("files"),
        "{text}"
    );
    let (_, text) = run(&tool, json!({"action": "read", "step": "each"})).await;
    assert!(
        text.contains("for_each") && text.contains("refactor"),
        "{text}"
    );
    let (error, text) = run(&tool, json!({"action": "read", "step": "zzz"})).await;
    assert!(error && text.contains("the steps are"), "{text}");
}

const SPECIFIC: &str = "name: specific\ninputs:\n  instruction: { type: string, description: \"What to do to each file\" }\nworkflow:\n  - name: change\n    task: \"Move the parser state into ParseCtx.\"\n  - name: test\n    command: \"cargo test\"\n";

fn specific(memory: &Arc<Memory>, project: &std::path::Path) -> LoopTool {
    let bundle = sven_harness_spec::plan_author::compose(SPECIFIC).unwrap();
    let mut state = memory.state.lock().unwrap();
    state.held = Some(Held {
        digest: revision_digest(&bundle),
        bundle,
        protected: BTreeSet::new(),
        started: BTreeSet::new(),
        run_active: false,
        source: Some("cleanup".into()),
    });
    state.values.insert(
        "instruction".into(),
        json!("Move the parser state into ParseCtx."),
    );
    drop(state);
    std::fs::create_dir_all(project.join(".agents")).unwrap();
    LoopTool::new(
        Some(memory.clone() as Arc<dyn ConversationLoop>),
        Some(project.into()),
    )
    .with_library(Arc::new(DirectoryLibrary::new(Some(project.into()), None)))
}

/// Spec SAV-6, SAV-7, SAV-8: the model copies the plan as a document, a
/// template save with a leftover literal is refused naming it, and after
/// the agent makes the loop generic the saved template compiles, holds no
/// filled value, and is a new loop that leaves its source alone.
#[tokio::test]
async fn an_agent_makes_a_specific_loop_generic_and_saves_it_as_a_template() {
    let project = tempfile::tempdir().unwrap();
    let memory = Arc::new(Memory::default());
    let tool = specific(&memory, project.path());

    let (error, yaml) = run(&tool, json!({"action": "read", "as_yaml": true})).await;
    assert!(!error, "{yaml}");
    assert!(
        yaml.contains("default: Move the parser state into ParseCtx."),
        "{yaml}"
    );

    let (error, text) = run(&tool, json!({"action": "save", "template": true})).await;
    assert!(error, "{text}");
    assert!(
        text.contains("Move the parser state into ParseCtx.") && text.contains("step `change`"),
        "the refusal names the literal and the step: {text}"
    );
    assert!(
        !project.path().join(".agents/loops").exists(),
        "nothing was saved"
    );

    let (error, text) = run(
        &tool,
        edit(json!([{"op": "change", "step": "change",
                     "with": "task: \"Do this to every file: {{ inputs.instruction }}\""}])),
    )
    .await;
    assert!(!error, "{text}");
    let (error, text) = run(&tool, json!({"action": "save", "template": true})).await;
    assert!(!error, "{text}");
    assert!(
        text.contains("cleanup-template"),
        "never the source's own name: {text}"
    );
    let saved = std::fs::read_to_string(
        project
            .path()
            .join(".agents/loops/cleanup-template/harness.yaml"),
    )
    .unwrap();
    assert!(
        !saved.contains("ParseCtx"),
        "no filled value remains: {saved}"
    );
    assert!(HarnessBundle {
        document: saved,
        ..HarnessBundle::default()
    }
    .compile()
    .is_ok());
    assert!(!project.path().join(".agents/loops/cleanup").exists());
    assert!(
        memory.state.lock().unwrap().saved.is_empty(),
        "a template is not the plan's source"
    );

    // A name of the source is refused.
    let (error, text) = run(
        &tool,
        json!({"action": "save", "template": true, "name": "cleanup"}),
    )
    .await;
    assert!(error && text.contains("came from"), "{text}");
}

/// Spec AUT-1: who is calling is the machine's stamp on the call, never a
/// process flag: a call stamped as the person's is the person's while a loop
/// turn is in flight at the desk, and a call with no stamp, or one that is not
/// the person's, has no authority.
#[tokio::test]
async fn authority_is_the_calls_origin_not_the_desks_turn() {
    let memory = Memory::with_plan(&[]);
    open_loop_turn(&memory);
    let tool = tool(&memory);
    let (error, text) = run(&tool, json!({"action": "control", "do": "start"})).await;
    assert!(!error, "a person's call is the person's: {text}");
    for origin in ["loop", "notice", "bogus"] {
        let (error, _) =
            run_stamped(&tool, json!({"action": "control", "do": "start"}), origin).await;
        assert!(error, "{origin}");
    }
    let (error, _) = run_stamped(&tool, json!({"action": "save"}), "notice").await;
    assert!(error, "a notice's turn does not save");
    let unstamped = tool
        .execute(&ToolCall {
            id: "c".into(),
            name: "loop".into(),
            args: json!({"action": "control", "do": "start"}),
        })
        .await;
    assert!(unstamped.is_error, "no stamp: fail closed");
}

/// Spec FLD-3: a fill while a run drives the plan but no turn of it is in
/// flight is refused with a reason, not answered "filled".
#[tokio::test]
async fn a_fill_with_a_run_driving_and_no_turn_open_is_refused() {
    let memory = Memory::with_plan(&[]);
    memory
        .desk
        .open(&memory.held().bundle.compile().unwrap().plan);
    memory
        .driven
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (error, text) = run(
        &tool(&memory),
        json!({"action": "fill", "name": "files", "value": ["a.rs"]}),
    )
    .await;
    assert!(error && text.contains("no turn"), "{text}");
    assert!(memory.state.lock().unwrap().fills.is_empty());
}
