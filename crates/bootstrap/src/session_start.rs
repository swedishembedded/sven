// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for resumable, auditable agent
// sessions for its clients. If your team needs expertise in agent execution
// kernels then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a session holds before its first dispatch: the conversation its
//! machine reads and the context its kernel starts from.
//!
//! Both are derived either from nothing (a fresh session) or from a kernel
//! snapshot (a resumed one), and both must be complete before the runtime is
//! spawned: seeding after a dispatch would break the thread's append-only
//! order, and restoring after spawning would re-enter the initial state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sven_executors::ThreadStore;
use sven_hsm::submachine::ErasedMachine;
use sven_hsm::{Context, Principal, Snapshot, ToolCallId};
use sven_machines::machines::loop_core::LoopState;
use sven_model::Message;
use sven_tool_registry::{ToolOffer, ToolRegistry};
use sven_turn::AgentRuntimeContext;
use sven_vocab::AgentMode;

use crate::context::RuntimeContext;
use crate::context_wiring::ContextWiring;
use crate::Config;

/// Which thread each call id belongs to, shared by the turn and tool executors.
pub(crate) type CallThreads = Arc<Mutex<HashMap<ToolCallId, (String, String)>>>;

/// What the session's first thread is seeded from.
pub(crate) struct ConversationSeed<'a> {
    pub mode: &'a str,
    pub agent_mode: AgentMode,
    /// Whose tool notes join the prompt, and whose journal is told of results.
    pub runtime_ctx: &'a RuntimeContext,
    pub context: &'a Option<ContextWiring>,
    pub config: &'a Config,
    pub initial_history: &'a [Message],
    pub snapshot: Option<&'a Snapshot>,
}

/// The conversation store and call registry a session starts with.
///
/// The system message, then prior history, go into the thread this mode's
/// machine actually reads (`sven_machines::mode::primary_thread`): seeding the
/// wrong thread is silent, the machine just starts with nothing. A note for a
/// tool joins the system prompt only when the registry offers that tool.
/// `initial_history` never carries a system message by convention, so the
/// system message is never duplicated.
///
/// A session resumed in the middle of a turn still holds calls the model
/// proposed and nothing has answered; their results are filed under the
/// model's ids, which only the returned registry knows.
pub(crate) fn seed_conversation(
    seed: ConversationSeed<'_>,
    runtime: &mut AgentRuntimeContext,
    tool_registry: &ToolRegistry,
) -> (Arc<Mutex<ThreadStore>>, CallThreads) {
    let thread = sven_machines::mode::primary_thread(seed.mode);
    let mut store = ThreadStore::new();
    if let Some(journal) = &seed.runtime_ctx.journal {
        // Recall waits for a result that is not in the journal yet.
        let due = journal.reader.due().clone();
        store.on_call_result(move |call| due.expect(call));
    }
    for note in &seed.runtime_ctx.tool_prompt_notes {
        if tool_registry.get(&note.tool).is_some() {
            let appended = runtime.append_system_prompt.get_or_insert_with(String::new);
            if !appended.is_empty() {
                appended.push_str("\n\n");
            }
            appended.push_str(&note.note);
        }
    }
    if let Some(system_prompt) = runtime.build_system_prompt(seed.agent_mode) {
        store.append_system_prompt(thread, system_prompt);
    }
    for msg in ContextWiring::seed(seed.context, seed.config, seed.initial_history) {
        store.append(thread, msg);
    }
    let mut calls = HashMap::new();
    if let Some(snapshot) = seed.snapshot {
        let turn = LoopState::load(&snapshot.context);
        calls.extend(store.recover_open_calls(thread, turn.proposed.values()));
        hold_back_unseen(&turn, &snapshot.context, tool_registry);
        refuse_unreadable(&turn, &store, &calls, tool_registry);
    }
    (Arc::new(Mutex::new(store)), Arc::new(Mutex::new(calls)))
}

/// Refuses the calls of the resumed `turn` whose arguments could not be read
/// (garbled, or cut off at the output limit), as when the model made them. The
/// kernel's record of such a call has no arguments (`null`), which no readable
/// call has; one that waited for a person's approval must not run on that.
fn refuse_unreadable(
    turn: &LoopState,
    store: &ThreadStore,
    calls: &HashMap<ToolCallId, (String, String)>,
    tool_registry: &ToolRegistry,
) {
    for call in turn.proposed.values().filter(|call| call.args.is_null()) {
        let written = calls
            .get(&call.call_id)
            .and_then(|(thread, id)| store.written_call(thread, id))
            .map_or("", |function| function.arguments.as_str());
        tool_registry.refuse_unparsed(call.call_id, &call.name, written);
    }
}

/// Holds the calls of the resumed `turn` to what they were held to when the
/// model made them: one that waited for a person's approval, of a tool the
/// model was not given the definition of, is still not run unseen.
fn hold_back_unseen(turn: &LoopState, context: &Context, tool_registry: &ToolRegistry) {
    let offered = tool_registry.offer(&ToolOffer {
        names: &turn.tools,
        all_tools_mode: &turn.all_tools_mode,
        active: &context.active_tools,
    });
    let unseen: Vec<ToolCallId> = turn
        .proposed
        .values()
        .filter(|call| offered.withheld.contains(&call.name))
        .map(|call| call.call_id)
        .collect();
    tool_registry.hold_back(&unseen);
}

/// What the kernel context is built from besides the snapshot.
pub(crate) struct ContextSeed<'a> {
    pub config: &'a Config,
    /// Facts the caller set; they override the configured budgets.
    pub caller_facts: serde_json::Map<String, serde_json::Value>,
    pub ask_question_available: bool,
    pub principal: Option<Principal>,
    pub parallel_execution: bool,
}

/// The context the kernel starts from, restoring `machine` to the snapshot's
/// state when there is one.
///
/// Configured budgets come first so the caller's facts can replace them;
/// what the registry holds and whether a child spawner exists are facts about
/// the session, not preferences, so they are set last.
pub(crate) fn initial_context(
    machine: &mut dyn ErasedMachine,
    snapshot: Option<Snapshot>,
    seed: ContextSeed<'_>,
) -> anyhow::Result<Context> {
    let mut ctx = match snapshot {
        Some(snapshot) => {
            machine.restore_state(&snapshot.state)?;
            snapshot.context
        }
        None => Context::new(),
    };
    let agent = &seed.config.agent;
    ctx.set_fact(
        sven_machines::MAX_TOOL_ROUNDS_FACT,
        serde_json::json!(agent.max_tool_rounds),
    );
    if let Some(retries) = agent.transient_retries {
        ctx.set_fact(
            sven_machines::TRANSIENT_RETRIES_BUDGET_FACT,
            serde_json::json!(retries),
        );
    }
    if let Some(delay_ms) = agent.transient_retry_delay_ms {
        ctx.set_fact(
            sven_machines::TRANSIENT_RETRY_DELAY_FACT,
            serde_json::json!(delay_ms),
        );
    }
    ctx.facts.extend(seed.caller_facts);
    ctx.set_fact(
        sven_machines::ASK_QUESTION_AVAILABLE_FACT,
        serde_json::json!(seed.ask_question_available),
    );
    ctx.principal = seed.principal;
    if seed.parallel_execution {
        ctx.set_fact("parallel_execution", serde_json::json!(true));
    }
    Ok(ctx)
}
