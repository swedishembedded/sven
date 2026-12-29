// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans for agent work that a person can read,
// steer and trust at every step, for its clients. If your team needs
// expertise in visible, checkable agent plans then you can procure our
// services by sending an email to info@swedishembedded.com.
//! What the journal says about a loop that a conversation holds: the plan's
//! outline, who changed it, where a turn's prompt came from, and the facts a
//! pane shows (a value and its source, a step's verdict).
//!
//! The host writes the outline when it accepts a revision, so everything a
//! surface draws is computable from the journal alone (JNL-6), without the
//! compiler. The compiled plan stays the engine's; this is its reading
//! surface: each step's kind, its one grey line, the values it reads and
//! sets, and which steps it takes its input from.

use serde::{Deserialize, Serialize};

/// What a step does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// The conversation's agent is prompted.
    Message,
    /// A command runs; its exit status decides.
    Command,
    /// The body repeats for each item of a list.
    ForEach,
    #[serde(other)]
    Unknown,
}

/// Whose conversation a message step's turns are taken in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepContext {
    /// The turns are the next turns of the conversation's thread.
    #[default]
    Conversation,
    /// The step has a thread of its own.
    Own,
}

impl StepContext {
    #[must_use]
    pub fn is_conversation(&self) -> bool {
        *self == Self::Conversation
    }
}

/// One step of a plan, as a pane lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineStep {
    /// The step's name: its identity in the plan and in the journal.
    pub name: String,
    pub title: String,
    pub kind: StepKind,
    /// The grey line: the first line of the prompt, the command, or for a
    /// for-each the name of the list it runs over.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub line: String,
    /// The whole prompt of a message step, or the whole command of a command
    /// step (PAN-12). Empty for a for-each.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// What is true when the step is done (`done`, STP-5); empty when the
    /// step has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub done: String,
    /// A step the model may not remove or weaken in its own turn (EDT-5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    #[serde(default, skip_serializing_if = "StepContext::is_conversation")]
    pub context: StepContext,
    /// The checks the step has, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// The fields the step reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads_fields: Vec<String>,
    /// The fields the step sets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets_fields: Vec<String>,
    /// The steps whose output the step reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads_steps: Vec<String>,
    /// For a for-each, the steps of its body, once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<OutlineStep>,
}

/// A field of the plan: an input or a variable (section 10.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineField {
    pub name: String,
    /// One sentence: what the value is and where to find it (FLD-1).
    pub description: String,
    /// A run cannot go on without a value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// The default, as a short text, when the field has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A plan, as the conversation holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopOutline {
    pub name: String,
    pub steps: Vec<OutlineStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<OutlineField>,
}

/// What a loop prompt was for (JRN-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    /// The step's own prompt.
    Step,
    /// Asks the model to confirm that the step is really done.
    Confirm,
    /// Asks the model to repair what a check found.
    Repair,
    /// Asks for the values of fields that have none.
    Fill,
    /// Goes on after a pause, a restart or a person's message.
    Resume,
    /// Asks for the verdict, or for another turn on the same step.
    Continue,
    #[serde(other)]
    Unknown,
}

/// The turn a loop prompt asks for: which prompt of which attempt of which
/// step. The host adds the run when it writes the prompt into the thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopTurn {
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub attempt: u64,
    /// Which prompt of the attempt, from 1.
    pub turn: u32,
    pub prompt: PromptKind,
}

/// Where a message came from, when it is not a person's words (JRN-2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageOrigin {
    /// A prompt that a loop's machine wrote into the thread. It carries no
    /// authority of a person.
    Loop {
        run: String,
        step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        attempt: u64,
        /// Which prompt of the attempt, from 1.
        turn: u32,
        prompt: PromptKind,
    },
    #[serde(other)]
    Unknown,
}

/// Who changed a plan (JRN-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedBy {
    /// The person.
    Person,
    /// The model, in a turn the person started.
    ModelInPersonTurn,
    /// The model, in a turn that a loop prompt started.
    ModelInLoopTurn,
    #[serde(other)]
    Unknown,
}

/// Where a field's value came from (FLD-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueSource {
    Person,
    Model,
    Command,
    Default,
    #[serde(other)]
    Unknown,
}

/// What a step's verdict says (VRD-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictStatus {
    Done,
    Blocked,
    #[serde(other)]
    Unknown,
}

/// A fact of the conversation's loop, told to a surface that lives in the
/// host's own process as it is journaled (a terminal): what the journal's
/// `loop_revision_accepted` and `loop_filled` entries say, and that the loop
/// was removed. A surface that reads the journal never needs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "fact", rename_all = "snake_case")]
pub enum LoopFact {
    /// A revision of the plan was accepted.
    Revision {
        loop_id: String,
        revision: u64,
        digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<ChangedBy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outline: Option<LoopOutline>,
        /// The revision's text, when the journal holds it inline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bundle: Option<String>,
        /// The saved loop or template the plan was written from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// The digest of the source's revision it was written from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_digest: Option<String>,
    },
    /// A field got its value before the start.
    Filled {
        field: String,
        value: String,
        source: ValueSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_at: Option<String>,
    },
    /// The loop was removed from the conversation.
    Closed,
}
