// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that find, write and change a plan a
// person watches and steers, for its clients. If your team needs expertise in
// agent plans inside a conversation then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The port between the `loop` tool and the host that holds the
//! conversation's loop (SL-SPEC-014 PRO-6). The tool calls it directly, not
//! over the wire; the host's session actor is the one writer of the loop's
//! facts, so a call and a person's command meet there.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use sven_harness_spec::HarnessBundle;
use sven_interaction::LoopPane;
use sven_vocab::loop_plan::{ChangedBy, ValueSource};

/// The plan a conversation holds, with what a call is judged against.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub bundle: HarnessBundle,
    /// The revision digest, which an edit names as its base.
    pub digest: String,
    /// The steps protected by who wrote them (EDT-3).
    pub protected: BTreeSet<String>,
    /// The steps that started in the run (EDT-1).
    pub started: BTreeSet<String>,
    /// A run of the plan has not ended.
    pub run_active: bool,
    /// The saved loop or template the plan was written from.
    pub source: Option<String>,
}

/// How a plan changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// A whole new plan; `replace` says the held one may go.
    Write { replace: bool },
    /// Operations on the held plan.
    Edit,
}

/// A revision to accept as the conversation's loop (JRN-6).
#[derive(Debug, Clone)]
pub struct Change {
    pub kind: ChangeKind,
    pub bundle: HarnessBundle,
    /// The digest the change was made on; the host refuses a stale one.
    pub base: Option<String>,
    pub by: ChangedBy,
    pub source: Option<String>,
    /// What was done, in words, for the journal.
    pub operations: Vec<String>,
}

/// What the model asks of the loop's run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Start,
    Pause,
    Resume,
    Rerun {
        step: String,
        item: Option<String>,
        with_stale: bool,
    },
}

/// A value for a field of a plan that no run has started (FLD-3).
#[derive(Debug, Clone, PartialEq)]
pub struct PreFill {
    pub name: String,
    pub value: Value,
    pub source: ValueSource,
    pub found_at: Option<String>,
}

const NOT_HERE: &str =
    "this session holds no loop of its own: a loop is made and run in a conversation \
that a host drives (for example a connected computer)";

/// The conversation's loop, as the tool reaches it. A session that holds no
/// loop answers every plan call with why; one that a loop drives answers at
/// its desk only.
#[async_trait]
pub trait ConversationLoop: Send + Sync + std::fmt::Debug {
    /// What the plan stands on right now, without waiting: enough to tell
    /// whether a call needs the person's approval. `None` when no plan is
    /// held or none can be.
    fn peek(&self) -> Option<Held> {
        None
    }

    /// The plan and its standing, in full.
    async fn held(&self) -> Option<Held> {
        self.peek()
    }

    /// The pane the person sees, read from the journal.
    async fn pane(&self) -> Option<LoopPane> {
        None
    }

    /// Accepts `change` as the conversation's loop and journals it.
    ///
    /// # Errors
    ///
    /// Why the host refuses it, in words the model can act on.
    async fn accept(&self, _change: Change) -> Result<String, String> {
        Err(NOT_HERE.into())
    }

    /// Gives an input of the held plan its value before the start.
    ///
    /// # Errors
    ///
    /// Why the host refuses it.
    async fn fill(&self, _fill: PreFill) -> Result<(), String> {
        Err(NOT_HERE.into())
    }

    /// Starts, pauses, resumes or reruns.
    ///
    /// # Errors
    ///
    /// Why the host refuses it.
    async fn control(&self, _control: Control) -> Result<String, String> {
        Err(NOT_HERE.into())
    }

    /// The held plan was saved as the loop `name` (not as a template): it is
    /// the plan's source from now on, so a pane offers "Update <name>" while
    /// the plan differs from it (SAV-1). The plan itself does not change.
    ///
    /// # Errors
    ///
    /// Why the host cannot note it.
    async fn saved(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    /// A loop drives the conversation: its run has not ended (running,
    /// paused or Blocked). A thread has one driver (DRV-2).
    fn drives(&self) -> bool {
        false
    }

    /// The values the plan's fields hold, read from the record (SAV-7).
    ///
    /// # Errors
    ///
    /// Why the record cannot be read: a template check against no values
    /// would pass what it must refuse, so the caller refuses the save.
    async fn fills(&self) -> Result<std::collections::BTreeMap<String, Value>, String> {
        Err(NOT_HERE.into())
    }

    /// The plan as one document that compiles, filled inputs written as their
    /// values (SAV-6): the bytes a client copies.
    ///
    /// # Errors
    ///
    /// Why nothing can be copied.
    async fn yaml(&self) -> Result<String, String> {
        Err(NOT_HERE.into())
    }

    /// The desk that answers `report` and `fill` while a run drives the
    /// conversation.
    fn desk(&self) -> Option<Arc<sven_harness_runtime::LoopDesk>> {
        None
    }
}
